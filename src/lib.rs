//! Claude Usage Tray.
//!
//! The crate is split into pure, unit-testable logic (models, parsing,
//! formatting, geometry, configuration) and a thin Win32 front-end (tray icon,
//! taskbar overlay, popup, settings dialog). The binary (`src/main.rs`) only
//! wires them together.

// windows-sys models Win32 handles (HWND, HDC, HFONT, …) as raw pointers.
// They are opaque values that are only passed back to the OS and never
// dereferenced in Rust, so this lint only produces false positives here.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

pub mod cache;
pub mod config;
pub mod installer;
pub mod localtime;
pub mod logging;
pub mod models;
pub mod paths;
pub mod startup;
pub mod taskbar;
pub mod tray;
pub mod ui;
pub mod usage;

#[cfg(windows)]
pub mod app;
#[cfg(windows)]
pub mod single_instance;
#[cfg(windows)]
pub mod win;

/// Product name used for the window titles, registry value and data folder.
pub const APP_NAME: &str = "ClaudeUsageTray";
/// Human readable name.
pub const APP_DISPLAY_NAME: &str = "Claude Usage Tray";
/// Crate version.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
