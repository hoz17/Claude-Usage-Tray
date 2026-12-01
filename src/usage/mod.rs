//! Usage acquisition: the provider abstraction, the Claude Code provider and
//! the background service that runs it.

pub mod locate;
pub mod parser;
pub mod provider;
pub mod service;

#[cfg(windows)]
pub mod claude_code;
#[cfg(windows)]
pub mod process;

pub use provider::{ProviderInfo, UsageError, UsageProvider};
