//! Claude Code CLI provider.
//!
//! Uses the CLI's stream-json control protocol: one `get_usage` control
//! request, answered locally by the CLI with the plan's rate-limit
//! utilisation (the same data `/usage` shows). No prompt is sent, so no model
//! call happens, and the CLI uses its own authentication – this app never
//! reads or stores credentials. See `docs/claude-code-usage-research.md`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use chrono::Utc;

use crate::models::UsageSnapshot;
use crate::usage::locate::{self, LocateEnv};
use crate::usage::parser;
use crate::usage::process::{self, ProcessSpec};
use crate::usage::provider::{ProviderInfo, UsageError, UsageProvider};
use crate::{log_debug, log_info, log_warn};

/// Arguments that enable the control protocol (always required).
const BASE_ARGS: &[&str] = &[
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
];

/// Arguments that make the helper process cheap and side-effect free. Older
/// CLIs may not know some of them; on `unknown option` we fall back to
/// `BASE_ARGS` only.
const LEAN_ARGS: &[&str] = &[
    "--no-session-persistence",
    "--strict-mcp-config",
    "--tools",
    "",
    "--safe-mode",
    "--disable-slash-commands",
];

/// Environment for the helper process only: no telemetry, no auto-update in
/// a process that lives for a second.
///
/// Never `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC`: it puts the CLI in
/// "essential-traffic" mode, whose HTTP layer refuses `GET /api/oauth/usage`
/// locally (`reason: "essential-traffic-only"`, no request is sent). The CLI
/// then answers `get_usage` with `rate_limits: null`, or with the usage
/// snapshot another Claude Code process cached in `~/.claude.json` if that is
/// less than an hour old – which made the failure look intermittent.
/// `DISABLE_TELEMETRY` only selects "no-telemetry" mode, which still allows it.
const CHILD_ENV: &[(&str, &str)] = &[("DISABLE_TELEMETRY", "1"), ("DISABLE_AUTOUPDATER", "1")];

/// Inherited variables removed for the helper process (see `CHILD_ENV`): the
/// helper exists only to make the usage request this variable blocks.
const CHILD_ENV_REMOVE: &[&str] = &["CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"];

const MAX_STDOUT: usize = 4 * 1024 * 1024;
const VERSION_TIMEOUT: Duration = Duration::from_secs(20);

pub struct ClaudeCodeProvider {
    explicit_path: Option<PathBuf>,
    timeout: Duration,
    working_dir: Option<PathBuf>,
    resolved: Mutex<Option<PathBuf>>,
    minimal_args: AtomicBool,
    counter: AtomicU64,
}

impl ClaudeCodeProvider {
    pub fn new(explicit_path: Option<PathBuf>, timeout: Duration, working_dir: PathBuf) -> Self {
        Self {
            explicit_path,
            timeout,
            working_dir: Some(working_dir),
            resolved: Mutex::new(None),
            minimal_args: AtomicBool::new(false),
            counter: AtomicU64::new(0),
        }
    }

    fn executable(&self) -> Result<PathBuf, UsageError> {
        let mut guard = self.resolved.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(p) = guard.as_ref() {
            if p.is_file() {
                return Ok(p.clone());
            }
        }
        match locate::find_claude(self.explicit_path.as_deref(), &LocateEnv::from_process()) {
            Some(p) => {
                log_info!("Claude Code CLI found at {}", p.display());
                *guard = Some(p.clone());
                Ok(p)
            }
            None => {
                if guard.take().is_some() {
                    log_warn!("Claude Code CLI disappeared from its previous location");
                }
                Err(UsageError::CliNotFound)
            }
        }
    }

    fn forget_executable(&self) {
        let mut guard = self.resolved.lock().unwrap_or_else(|p| p.into_inner());
        *guard = None;
    }

    fn cwd(&self) -> Option<&Path> {
        self.working_dir.as_deref().filter(|p| p.is_dir())
    }

    fn spawn_error(e: std::io::Error) -> UsageError {
        if e.kind() == std::io::ErrorKind::NotFound {
            UsageError::CliNotFound
        } else {
            UsageError::Io(e.to_string())
        }
    }

    fn run_get_usage(&self, exe: &Path, minimal: bool) -> Result<UsageSnapshot, UsageError> {
        let request_id = format!("cut-{}", self.counter.fetch_add(1, Ordering::Relaxed) + 1);
        let mut request = parser::build_get_usage_request(&request_id);
        request.push('\n');

        let mut args: Vec<&str> = BASE_ARGS.to_vec();
        if !minimal {
            args.extend_from_slice(LEAN_ARGS);
        }
        let out = process::run_hidden(&ProcessSpec {
            program: exe,
            args: &args,
            stdin: request.as_bytes(),
            cwd: self.cwd(),
            env: CHILD_ENV,
            env_remove: CHILD_ENV_REMOVE,
            timeout: self.timeout,
            max_stdout: MAX_STDOUT,
        })
        .map_err(Self::spawn_error)?;

        log_debug!(
            "claude get_usage finished: exit={:?} timed_out={} elapsed={} ms stdout={} B stderr={} B",
            out.exit_code,
            out.timed_out,
            out.elapsed.as_millis(),
            out.stdout.len(),
            out.stderr.len()
        );

        // A reply printed before a timeout/kill is still a valid reply.
        if let Some(result) = parser::scan_output(&out.stdout, &request_id, Utc::now()) {
            return result;
        }
        if out.timed_out {
            return Err(UsageError::Timeout(self.timeout));
        }
        if out.exit_code == Some(0) && out.stderr.trim().is_empty() {
            return Err(UsageError::Protocol(
                "Claude Code exited without answering get_usage".into(),
            ));
        }
        Err(parser::classify_failure(out.exit_code, &out.stderr))
    }
}

impl UsageProvider for ClaudeCodeProvider {
    fn name(&self) -> &'static str {
        "claude-code"
    }

    fn fetch_usage(&self) -> Result<UsageSnapshot, UsageError> {
        let exe = self.executable()?;
        let minimal = self.minimal_args.load(Ordering::Relaxed);
        match self.run_get_usage(&exe, minimal) {
            Err(UsageError::UnknownOption(opt)) if !minimal => {
                log_warn!(
                    "Claude Code rejected option {opt}; retrying with the minimal argument set"
                );
                self.minimal_args.store(true, Ordering::Relaxed);
                self.run_get_usage(&exe, true)
            }
            Err(UsageError::CliNotFound) => {
                self.forget_executable();
                Err(UsageError::CliNotFound)
            }
            other => other,
        }
    }

    fn detect(&self) -> Result<ProviderInfo, UsageError> {
        let exe = self.executable()?;
        let out = process::run_hidden(&ProcessSpec {
            program: &exe,
            args: &["--version"],
            stdin: b"",
            cwd: self.cwd(),
            env: CHILD_ENV,
            env_remove: CHILD_ENV_REMOVE,
            timeout: VERSION_TIMEOUT,
            max_stdout: 64 * 1024,
        })
        .map_err(Self::spawn_error)?;
        if out.timed_out {
            return Err(UsageError::Timeout(VERSION_TIMEOUT));
        }
        match parser::parse_version(&out.stdout) {
            Some(version) => Ok(ProviderInfo {
                executable: exe,
                version,
            }),
            None => Err(parser::classify_failure(out.exit_code, &out.stderr)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression: with this variable the CLI refuses the usage request
    /// locally and every refresh reports "temporarily unavailable".
    #[test]
    fn helper_never_runs_in_essential_traffic_mode() {
        const BLOCKING: &str = "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC";
        assert!(CHILD_ENV.iter().all(|(k, _)| *k != BLOCKING));
        assert!(CHILD_ENV_REMOVE.contains(&BLOCKING));
    }
}
