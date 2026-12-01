//! Taskbar widget: discovery of the taskbar / notification area, pure
//! geometry and positioning, change notifications and the overlay window.

pub mod geometry;
pub mod positioning;

#[cfg(windows)]
pub mod discovery;
#[cfg(windows)]
pub mod events;
#[cfg(windows)]
pub mod monitor;
#[cfg(windows)]
pub mod window;
