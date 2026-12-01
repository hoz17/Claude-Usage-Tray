//! Configuration (`%APPDATA%\ClaudeUsageTray\config.toml`).

pub mod settings;

pub use settings::{
    from_toml_str, load, refresh_label, save, to_toml_string, Config, Loaded, WidgetLayout,
    REFRESH_CHOICES,
};
