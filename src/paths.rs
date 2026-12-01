//! Locations of the app's files.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct AppPaths {
    /// `%APPDATA%\ClaudeUsageTray`
    pub root: PathBuf,
    pub config_file: PathBuf,
    pub cache_file: PathBuf,
    pub logs_dir: PathBuf,
    pub log_file: PathBuf,
}

impl AppPaths {
    /// Builds the paths under `base` (normally `%APPDATA%`).
    pub fn under(base: &Path) -> Self {
        let root = base.join(crate::APP_NAME);
        let logs_dir = root.join("logs");
        Self {
            config_file: root.join("config.toml"),
            cache_file: root.join("cache.json"),
            log_file: logs_dir.join("app.log"),
            logs_dir,
            root,
        }
    }

    /// `%APPDATA%`, falling back to `%USERPROFILE%\AppData\Roaming`, then the
    /// temp directory.
    pub fn resolve() -> Self {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(|h| PathBuf::from(h).join("AppData").join("Roaming"))
            })
            .unwrap_or_else(std::env::temp_dir);
        Self::under(&base)
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.logs_dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout() {
        let p = AppPaths::under(Path::new(r"C:\Users\u\AppData\Roaming"));
        assert_eq!(p.root, PathBuf::from(r"C:\Users\u\AppData\Roaming\ClaudeUsageTray"));
        assert_eq!(p.config_file, p.root.join("config.toml"));
        assert_eq!(p.cache_file, p.root.join("cache.json"));
        assert_eq!(p.log_file, p.root.join("logs").join("app.log"));
    }
}
