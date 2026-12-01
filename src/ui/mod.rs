//! User-facing text and the small windows (detail popup, settings dialog).

pub mod format;

#[cfg(windows)]
pub mod popup;
#[cfg(windows)]
pub mod settings;
