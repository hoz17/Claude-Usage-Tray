//! Single-instance guard (named mutex in the session namespace).

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};

use crate::win::msg::WM_APP_SECOND_INSTANCE;
use crate::win::wide;

const MUTEX_NAME: &str = "Local\\ClaudeUsageTray.SingleInstance.5b0c9f3e";

/// Held for the lifetime of the process.
pub struct InstanceGuard(HANDLE);

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: we own the mutex handle.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// Returns `None` if another instance already holds the mutex.
pub fn acquire() -> Option<InstanceGuard> {
    let name = wide(MUTEX_NAME);
    // SAFETY: NUL-terminated name; GetLastError read immediately after.
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        let already = GetLastError() == ERROR_ALREADY_EXISTS;
        if h.is_null() {
            // Could not create the mutex at all: run anyway rather than not at all.
            return Some(InstanceGuard(h));
        }
        if already {
            CloseHandle(h);
            return None;
        }
        Some(InstanceGuard(h))
    }
}

fn post_to_existing(main_class: &str, msg: u32) -> bool {
    let class = wide(main_class);
    // SAFETY: NUL-terminated class name.
    unsafe {
        let hwnd = FindWindowW(class.as_ptr(), std::ptr::null());
        !hwnd.is_null() && PostMessageW(hwnd, msg, 0, 0) != 0
    }
}

/// Asks the running instance to refresh and show its details.
pub fn signal_existing(main_class: &str) -> bool {
    post_to_existing(main_class, WM_APP_SECOND_INSTANCE)
}

/// Asks the running instance to exit and waits up to `timeout` for it to
/// release the instance mutex. Returns true if no instance is running anymore.
pub fn request_exit(main_class: &str, timeout: std::time::Duration) -> bool {
    if !post_to_existing(main_class, crate::win::msg::WM_APP_EXIT) {
        return true;
    }
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
        match acquire() {
            Some(_guard) => return true,
            None => continue,
        }
    }
    false
}
