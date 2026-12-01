//! Finding the Claude Code executable.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Environment needed to build the candidate list (injectable for tests).
#[derive(Debug, Clone, Default)]
pub struct LocateEnv {
    pub path_var: Option<std::ffi::OsString>,
    pub user_profile: Option<PathBuf>,
    pub app_data: Option<PathBuf>,
    pub local_app_data: Option<PathBuf>,
}

impl LocateEnv {
    pub fn from_process() -> Self {
        Self {
            path_var: std::env::var_os("PATH"),
            user_profile: std::env::var_os("USERPROFILE").map(PathBuf::from),
            app_data: std::env::var_os("APPDATA").map(PathBuf::from),
            local_app_data: std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        }
    }
}

/// File names probed in every `PATH` directory, in priority order. A real
/// executable is preferred over the npm `.cmd` shim.
const PATH_NAMES: &[&str] = &["claude.exe", "claude.cmd", "claude.bat"];

/// Ordered list of locations where Claude Code may be installed.
pub fn candidate_paths(env: &LocateEnv) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(path_var) = &env.path_var {
        for dir in std::env::split_paths(path_var) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            for name in PATH_NAMES {
                out.push(dir.join(name));
            }
        }
    }
    if let Some(home) = &env.user_profile {
        // Native installer (`claude install`).
        out.push(home.join(".local").join("bin").join("claude.exe"));
        // Legacy "local" installation.
        out.push(home.join(".claude").join("local").join("claude.exe"));
        out.push(home.join(".claude").join("local").join("claude.cmd"));
        // Scoop shim.
        out.push(home.join("scoop").join("shims").join("claude.exe"));
    }
    if let Some(appdata) = &env.app_data {
        // `npm install -g @anthropic-ai/claude-code`.
        out.push(appdata.join("npm").join("claude.cmd"));
    }
    if let Some(local) = &env.local_app_data {
        // winget links.
        out.push(local.join("Microsoft").join("WinGet").join("Links").join("claude.exe"));
    }
    dedup_case_insensitive(out)
}

fn dedup_case_insensitive(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for p in paths {
        let key = p.to_string_lossy().to_lowercase();
        if !seen.contains(&key) {
            seen.push(key);
            out.push(p);
        }
    }
    out
}

/// Resolves the executable: an explicit configured path wins (if it exists),
/// otherwise the first existing candidate.
pub fn find_claude(explicit: Option<&Path>, env: &LocateEnv) -> Option<PathBuf> {
    if let Some(p) = explicit {
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    candidate_paths(env).into_iter().find(|p| p.is_file())
}

/// True for `.cmd`/`.bat` shims (they run through cmd.exe).
pub fn is_batch_file(p: &Path) -> bool {
    p.extension()
        .and_then(OsStr::to_str)
        .map(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_order_and_dedup() {
        let env = LocateEnv {
            path_var: Some(std::ffi::OsString::from(r"C:\a;;C:\A;C:\b")),
            user_profile: Some(PathBuf::from(r"C:\Users\u")),
            app_data: Some(PathBuf::from(r"C:\Users\u\AppData\Roaming")),
            local_app_data: None,
        };
        let c = candidate_paths(&env);
        assert_eq!(c[0], PathBuf::from(r"C:\a\claude.exe"));
        assert_eq!(c[1], PathBuf::from(r"C:\a\claude.cmd"));
        // C:\A duplicates C:\a (case-insensitive) and is dropped.
        assert_eq!(c[3], PathBuf::from(r"C:\b\claude.exe"));
        assert!(c.contains(&PathBuf::from(r"C:\Users\u\.local\bin\claude.exe")));
        assert!(c.contains(&PathBuf::from(r"C:\Users\u\AppData\Roaming\npm\claude.cmd")));
    }

    #[test]
    fn explicit_missing_falls_back() {
        let env = LocateEnv::default();
        assert!(find_claude(Some(Path::new(r"Z:\definitely\missing\claude.exe")), &env).is_none());
    }

    #[test]
    fn batch_detection() {
        assert!(is_batch_file(Path::new(r"C:\x\claude.CMD")));
        assert!(is_batch_file(Path::new("claude.bat")));
        assert!(!is_batch_file(Path::new("claude.exe")));
    }
}
