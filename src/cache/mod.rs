//! Last good usage snapshot (`%APPDATA%\ClaudeUsageTray\cache.json`).
//!
//! The cache lets the widget show *something* right after startup or while
//! Claude Code is temporarily unavailable. Cached data is always presented as
//! cached (dimmed, with its age); it is never passed off as live data.

use crate::models::UsageSnapshot;
use serde::{Deserialize, Serialize};
use std::path::Path;

const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
struct CacheFile {
    format: u32,
    snapshot: UsageSnapshot,
}

/// Loads the cached snapshot. `Ok(None)` if there is no cache file.
pub fn load(path: &Path) -> Result<Option<UsageSnapshot>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let file: CacheFile = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if file.format != FORMAT_VERSION {
        return Err(format!("unsupported cache format {}", file.format));
    }
    Ok(Some(file.snapshot))
}

/// Saves atomically (temp file + rename).
pub fn save(path: &Path, snapshot: &UsageSnapshot) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = CacheFile {
        format: FORMAT_VERSION,
        snapshot: snapshot.clone(),
    };
    let text = serde_json::to_string_pretty(&file)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ScopedWindow, UsageWindow};
    use chrono::{DateTime, Utc};

    fn sample() -> UsageSnapshot {
        let t = |s: &str| DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc);
        UsageSnapshot {
            five_hour: UsageWindow::from_used(72.0, Some(t("2026-12-01T06:09:59Z"))),
            weekly: UsageWindow::from_used(58.0, None),
            scoped: vec![ScopedWindow {
                label: "Fable (weekly)".into(),
                window: UsageWindow::from_used(0.0, None).unwrap(),
            }],
            subscription_type: Some("team".into()),
            fetched_at: t("2026-12-01T02:15:00Z"),
            source: "test".into(),
        }
    }

    #[test]
    fn roundtrip_and_errors() {
        let dir = std::env::temp_dir().join(format!("cut-cache-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("cache.json");
        assert_eq!(load(&path).unwrap(), None);
        save(&path, &sample()).unwrap();
        assert_eq!(load(&path).unwrap(), Some(sample()));
        std::fs::write(&path, "{not json").unwrap();
        assert!(load(&path).is_err());
        std::fs::write(&path, r#"{"format":99,"snapshot":null}"#).unwrap();
        assert!(load(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
