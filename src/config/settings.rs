//! Config model, defaults, validation and TOML persistence.

use crate::models::Thresholds;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Refresh intervals offered in the settings dialog (seconds).
pub const REFRESH_CHOICES: [u32; 5] = [15, 30, 60, 300, 600];

const MIN_REFRESH: u32 = 15;
const MAX_REFRESH: u32 = 3600;

/// How the widget lays out its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WidgetLayout {
    /// One line on horizontal taskbars, two lines on vertical taskbars.
    #[default]
    Auto,
    SingleLine,
    TwoLines,
}

impl WidgetLayout {
    pub const ALL: [WidgetLayout; 3] = [
        WidgetLayout::Auto,
        WidgetLayout::SingleLine,
        WidgetLayout::TwoLines,
    ];

    pub fn label(self) -> &'static str {
        match self {
            WidgetLayout::Auto => "Automatic",
            WidgetLayout::SingleLine => "Single line",
            WidgetLayout::TwoLines => "Two lines",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Mirrors the HKCU Run entry (the registry is the source of truth).
    pub run_at_startup: bool,
    pub show_taskbar_widget: bool,
    pub refresh_interval_seconds: u32,
    pub show_five_hour: bool,
    pub show_weekly: bool,
    pub widget_layout: WidgetLayout,
    /// Percent at which values turn amber.
    pub warning_percent: f32,
    /// Percent at which values turn red.
    pub critical_percent: f32,
    /// Explicit path to `claude.exe` / `claude.cmd` (optional).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claude_path: Option<String>,
    /// Timeout for one Claude Code invocation.
    pub cli_timeout_seconds: u32,
    /// Only used when the notification area cannot be detected: distance in
    /// DIPs from the trailing taskbar edge at which the widget ends. When
    /// unset the widget stays hidden in that situation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notification_area_fallback_dip: Option<u32>,
    /// Write debug lines to the log.
    pub debug_logging: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            run_at_startup: false,
            show_taskbar_widget: true,
            refresh_interval_seconds: 60,
            show_five_hour: true,
            show_weekly: true,
            widget_layout: WidgetLayout::Auto,
            warning_percent: 75.0,
            critical_percent: 90.0,
            claude_path: None,
            cli_timeout_seconds: 30,
            notification_area_fallback_dip: None,
            debug_logging: false,
        }
    }
}

impl Config {
    /// Clamps every value into its valid range. Returns the fixed config and
    /// whether anything had to change.
    pub fn normalized(mut self) -> (Self, bool) {
        let before = self.clone();
        let d = Config::default();
        self.refresh_interval_seconds = self.refresh_interval_seconds.clamp(MIN_REFRESH, MAX_REFRESH);
        self.cli_timeout_seconds = self.cli_timeout_seconds.clamp(5, 120);
        let valid_pct = |v: f32| v.is_finite() && (1.0..=100.0).contains(&v);
        if !valid_pct(self.warning_percent) {
            self.warning_percent = d.warning_percent;
        }
        if !valid_pct(self.critical_percent) {
            self.critical_percent = d.critical_percent;
        }
        if self.warning_percent >= self.critical_percent {
            self.warning_percent = d.warning_percent;
            self.critical_percent = d.critical_percent;
        }
        if !self.show_five_hour && !self.show_weekly {
            self.show_five_hour = true;
        }
        if let Some(p) = &self.claude_path {
            if p.trim().is_empty() {
                self.claude_path = None;
            }
        }
        if let Some(v) = self.notification_area_fallback_dip {
            self.notification_area_fallback_dip = Some(v.min(2000));
        }
        let changed = self != before;
        (self, changed)
    }

    pub fn refresh_interval(&self) -> Duration {
        Duration::from_secs(u64::from(self.refresh_interval_seconds.clamp(MIN_REFRESH, MAX_REFRESH)))
    }

    pub fn cli_timeout(&self) -> Duration {
        Duration::from_secs(u64::from(self.cli_timeout_seconds.clamp(5, 120)))
    }

    pub fn thresholds(&self) -> Thresholds {
        Thresholds {
            warning: self.warning_percent,
            critical: self.critical_percent,
        }
    }

    pub fn claude_path(&self) -> Option<PathBuf> {
        self.claude_path.as_ref().map(PathBuf::from)
    }

    /// Index of the refresh interval in `REFRESH_CHOICES` (nearest match).
    pub fn refresh_choice_index(&self) -> usize {
        let v = self.refresh_interval_seconds;
        REFRESH_CHOICES
            .iter()
            .enumerate()
            .min_by_key(|(_, c)| c.abs_diff(v))
            .map(|(i, _)| i)
            .unwrap_or(2)
    }
}

/// Human label for a refresh interval.
pub fn refresh_label(seconds: u32) -> String {
    if seconds % 60 == 0 && seconds >= 60 {
        let m = seconds / 60;
        if m == 1 {
            "60 seconds".to_string()
        } else {
            format!("{m} minutes")
        }
    } else {
        format!("{seconds} seconds")
    }
}

const HEADER: &str = "\
# Claude Usage Tray configuration.
# Edit while the app is not running, or use Settings from the tray menu.
# refresh_interval_seconds: 15..3600 (Settings offers 15, 30, 60, 300, 600)
# widget_layout: \"auto\" | \"single_line\" | \"two_lines\"
# claude_path: optional full path to claude.exe / claude.cmd
# notification_area_fallback_dip: only used if the tray area cannot be detected

";

/// Serialises the config with an explanatory header.
pub fn to_toml_string(config: &Config) -> String {
    let body = toml::to_string_pretty(config).unwrap_or_default();
    format!("{HEADER}{body}")
}

/// Parses TOML text. Unknown keys are ignored, missing keys get defaults.
pub fn from_toml_str(text: &str) -> Result<Config, String> {
    toml::from_str::<Config>(text)
        .map(|c| c.normalized().0)
        .map_err(|e| e.to_string())
}

/// Result of loading the config file.
#[derive(Debug)]
pub struct Loaded {
    pub config: Config,
    /// The file did not exist (defaults were used).
    pub created: bool,
    /// The file existed but could not be parsed (defaults were used; the bad
    /// file was kept as `config.toml.bad`).
    pub error: Option<String>,
}

/// Loads the config. Never fails: falls back to defaults.
pub fn load(path: &Path) -> Loaded {
    match std::fs::read_to_string(path) {
        Ok(text) => match from_toml_str(&text) {
            Ok(config) => Loaded {
                config,
                created: false,
                error: None,
            },
            Err(e) => {
                let _ = std::fs::copy(path, path.with_extension("toml.bad"));
                Loaded {
                    config: Config::default(),
                    created: false,
                    error: Some(e),
                }
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Loaded {
            config: Config::default(),
            created: true,
            error: None,
        },
        Err(e) => Loaded {
            config: Config::default(),
            created: false,
            error: Some(e.to_string()),
        },
    }
}

/// Saves atomically (write temp file, then rename over the old file).
pub fn save(path: &Path, config: &Config) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, to_toml_string(config))?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_spec() {
        let c = Config::default();
        assert!(!c.run_at_startup);
        assert!(c.show_taskbar_widget);
        assert_eq!(c.refresh_interval_seconds, 60);
        assert!(c.show_five_hour);
        assert!(c.show_weekly);
    }

    #[test]
    fn roundtrip() {
        let c = Config {
            refresh_interval_seconds: 300,
            widget_layout: WidgetLayout::TwoLines,
            claude_path: Some(r"C:\tools\claude.exe".into()),
            ..Config::default()
        };
        let text = to_toml_string(&c);
        assert!(text.contains("refresh_interval_seconds = 300"));
        assert!(text.contains("widget_layout = \"two_lines\""));
        assert_eq!(from_toml_str(&text).unwrap(), c);
    }

    #[test]
    fn partial_file_gets_defaults() {
        let c = from_toml_str("show_weekly = false\nunknown_key = 1\n").unwrap();
        assert!(!c.show_weekly);
        assert!(c.show_five_hour);
        assert_eq!(c.refresh_interval_seconds, 60);
    }

    #[test]
    fn invalid_toml_is_error() {
        assert!(from_toml_str("refresh_interval_seconds = \"fast\"").is_err());
        assert!(from_toml_str("this is not toml").is_err());
    }

    #[test]
    fn normalisation() {
        let c = Config {
            refresh_interval_seconds: 1,
            cli_timeout_seconds: 0,
            warning_percent: 95.0,
            critical_percent: 90.0,
            show_five_hour: false,
            show_weekly: false,
            claude_path: Some("  ".into()),
            ..Config::default()
        };
        let (n, changed) = c.normalized();
        assert!(changed);
        assert_eq!(n.refresh_interval_seconds, 15);
        assert_eq!(n.cli_timeout_seconds, 5);
        assert_eq!(n.warning_percent, 75.0);
        assert_eq!(n.critical_percent, 90.0);
        assert!(n.show_five_hour);
        assert!(n.claude_path.is_none());
        let (_, changed) = Config::default().normalized();
        assert!(!changed);
    }

    #[test]
    fn refresh_choice_nearest() {
        let mut c = Config::default();
        assert_eq!(REFRESH_CHOICES[c.refresh_choice_index()], 60);
        c.refresh_interval_seconds = 280;
        assert_eq!(REFRESH_CHOICES[c.refresh_choice_index()], 300);
        assert_eq!(refresh_label(60), "60 seconds");
        assert_eq!(refresh_label(300), "5 minutes");
        assert_eq!(refresh_label(15), "15 seconds");
    }

    #[test]
    fn load_and_save_files() {
        let dir = std::env::temp_dir().join(format!("cut-config-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("config.toml");
        let loaded = load(&path);
        assert!(loaded.created);
        assert_eq!(loaded.config, Config::default());

        let c = Config {
            show_weekly: false,
            ..Config::default()
        };
        save(&path, &c).unwrap();
        let loaded = load(&path);
        assert!(!loaded.created);
        assert!(loaded.error.is_none());
        assert_eq!(loaded.config, c);

        std::fs::write(&path, "garbage = = =").unwrap();
        let loaded = load(&path);
        assert!(loaded.error.is_some());
        assert_eq!(loaded.config, Config::default());
        assert!(path.with_extension("toml.bad").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
