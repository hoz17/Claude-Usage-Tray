//! Plain data types shared by the provider, the cache and the UI.

pub mod usage;

pub use usage::{
    ErrorInfo, Freshness, ScopedWindow, Severity, Thresholds, UsageSnapshot, UsageState,
    UsageWindow,
};
