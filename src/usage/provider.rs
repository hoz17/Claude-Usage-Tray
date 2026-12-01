//! Provider abstraction. The UI only ever sees `UsageSnapshot` and
//! `UsageError`; how the data is obtained is private to the provider.

use crate::models::UsageSnapshot;
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

/// Source of Claude usage data.
///
/// Implementations are synchronous and are always called from the usage
/// worker thread (see `usage::service`), never from the UI thread.
pub trait UsageProvider: Send {
    /// Short name for logs.
    fn name(&self) -> &'static str;

    /// Fetches the current usage.
    fn fetch_usage(&self) -> Result<UsageSnapshot, UsageError>;

    /// Locates the backing tool and reports its version (diagnostics only).
    fn detect(&self) -> Result<ProviderInfo, UsageError>;
}

/// Result of `UsageProvider::detect`.
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderInfo {
    pub executable: PathBuf,
    pub version: String,
}

/// Why usage could not be obtained.
#[derive(Debug, Clone, PartialEq)]
pub enum UsageError {
    /// The Claude Code CLI could not be found.
    CliNotFound,
    /// The CLI reported that it is not logged in / authentication failed.
    NotLoggedIn(String),
    /// Plan rate limits do not apply to the current login (API key, Bedrock, …).
    RateLimitsUnavailable { subscription_type: Option<String> },
    /// The CLI does not support the request (too old).
    Unsupported(String),
    /// The CLI rejected a command line option (too old for the full flag set).
    UnknownOption(String),
    /// The CLI did not answer in time and was killed.
    Timeout(Duration),
    /// The CLI exited without a usable answer.
    ProcessFailed { code: Option<i32>, stderr: String },
    /// The answer could not be understood.
    Protocol(String),
    /// The answer contained neither a 5-hour nor a weekly window.
    NoUsageData,
    /// Plan limits apply, but Claude Code could not get them right now
    /// (`rate_limits: null`): the usage endpoint is rate limiting or
    /// unreachable. Retried with a longer back-off.
    TemporarilyUnavailable,
    /// Spawning / pipe I/O failed.
    Io(String),
}

impl UsageError {
    /// Stable identifier, used in logs and for change detection.
    pub fn kind(&self) -> &'static str {
        match self {
            UsageError::CliNotFound => "cli_not_found",
            UsageError::NotLoggedIn(_) => "not_logged_in",
            UsageError::RateLimitsUnavailable { .. } => "rate_limits_unavailable",
            UsageError::Unsupported(_) => "unsupported",
            UsageError::UnknownOption(_) => "unknown_option",
            UsageError::Timeout(_) => "timeout",
            UsageError::ProcessFailed { .. } => "process_failed",
            UsageError::Protocol(_) => "protocol",
            UsageError::NoUsageData => "no_usage_data",
            UsageError::TemporarilyUnavailable => "temporarily_unavailable",
            UsageError::Io(_) => "io",
        }
    }

    /// Server-side throttling / outage: retry later, not soon.
    pub fn wants_long_backoff(&self) -> bool {
        matches!(self, UsageError::TemporarilyUnavailable)
    }

    /// Short message suitable for the tooltip / popup.
    pub fn user_message(&self) -> String {
        match self {
            UsageError::CliNotFound => "Claude Code CLI not found".into(),
            UsageError::NotLoggedIn(_) => "Claude Code is not logged in (run `claude` and /login)".into(),
            UsageError::RateLimitsUnavailable { subscription_type } => match subscription_type {
                Some(s) => format!("Plan limits are not available for this login ({s})"),
                None => "Plan limits do not apply to this login (API key / cloud provider)".into(),
            },
            UsageError::Unsupported(_) => "This Claude Code version cannot report usage – update Claude Code".into(),
            UsageError::UnknownOption(o) => format!("Claude Code rejected option {o}"),
            UsageError::Timeout(d) => format!("Claude Code did not answer within {} s", d.as_secs()),
            UsageError::ProcessFailed { code, .. } => match code {
                Some(c) => format!("Claude Code exited with code {c}"),
                None => "Claude Code exited unexpectedly".into(),
            },
            UsageError::Protocol(_) => "Unexpected response from Claude Code".into(),
            UsageError::NoUsageData => "Claude Code returned no usage windows".into(),
            UsageError::TemporarilyUnavailable => {
                "Claude's usage service is temporarily unavailable (rate limited or offline)".into()
            }
            UsageError::Io(_) => "Could not run Claude Code".into(),
        }
    }
}

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UsageError::NotLoggedIn(d)
            | UsageError::Unsupported(d)
            | UsageError::Protocol(d)
            | UsageError::Io(d) => write!(f, "{}: {}", self.kind(), d),
            UsageError::UnknownOption(o) => write!(f, "{}: {}", self.kind(), o),
            UsageError::ProcessFailed { code, stderr } => {
                write!(f, "{}: exit={:?} stderr={}", self.kind(), code, stderr)
            }
            UsageError::Timeout(d) => write!(f, "{}: {:?}", self.kind(), d),
            UsageError::RateLimitsUnavailable { subscription_type } => {
                write!(f, "{}: subscription={:?}", self.kind(), subscription_type)
            }
            UsageError::CliNotFound | UsageError::NoUsageData | UsageError::TemporarilyUnavailable => {
                f.write_str(self.kind())
            }
        }
    }
}

impl std::error::Error for UsageError {}
