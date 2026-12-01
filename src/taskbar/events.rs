//! Out-of-context WinEvent hooks.
//!
//! `WINEVENT_OUTOFCONTEXT` means no DLL is injected anywhere: Windows queues
//! the events to this thread and calls the callback from our own message
//! loop. The callback never touches app state; it only posts a message to
//! the main window, which handles it like any other message.

use std::cell::Cell;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::win::msg::{
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND, OBJID_WINDOW, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_APP_TASKBAR_EVENT,
};

thread_local! {
    static TARGET: Cell<HWND> = const { Cell::new(std::ptr::null_mut()) };
    static WATCHED: Cell<[HWND; 2]> = const { Cell::new([std::ptr::null_mut(); 2]) };
}

unsafe extern "system" fn callback(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    let target = TARGET.with(|t| t.get());
    if target.is_null() {
        return;
    }
    let relevant = match event {
        EVENT_SYSTEM_FOREGROUND => true,
        EVENT_OBJECT_LOCATIONCHANGE => {
            id_object == OBJID_WINDOW && !hwnd.is_null() && WATCHED.with(|w| w.get().contains(&hwnd))
        }
        _ => false,
    };
    if relevant {
        PostMessageW(target, WM_APP_TASKBAR_EVENT, event as usize, hwnd as isize);
    }
}

fn hook(event: u32, pid: u32, flags: u32) -> HWINEVENTHOOK {
    // SAFETY: out-of-context hook with a valid callback; no module handle.
    unsafe {
        SetWinEventHook(
            event,
            event,
            std::ptr::null_mut(),
            Some(callback),
            pid,
            0,
            WINEVENT_OUTOFCONTEXT | flags,
        )
    }
}

pub struct WinEventHooks {
    foreground: HWINEVENTHOOK,
    location: HWINEVENTHOOK,
    location_pid: u32,
}

impl WinEventHooks {
    /// Installs the global foreground hook; events are posted to `target`.
    pub fn new(target: HWND) -> Self {
        TARGET.with(|t| t.set(target));
        Self {
            foreground: hook(EVENT_SYSTEM_FOREGROUND, 0, 0),
            location: std::ptr::null_mut(),
            location_pid: 0,
        }
    }

    pub fn foreground_installed(&self) -> bool {
        !self.foreground.is_null()
    }

    /// Watches location changes of the taskbar and its notification area
    /// (hook limited to Explorer's process). Re-hooks if Explorer's PID changed.
    pub fn watch(&mut self, explorer_pid: u32, taskbar: HWND, notify: HWND) {
        WATCHED.with(|w| w.set([taskbar, notify]));
        if explorer_pid != self.location_pid || self.location.is_null() {
            self.unhook_location();
            if explorer_pid != 0 {
                self.location = hook(EVENT_OBJECT_LOCATIONCHANGE, explorer_pid, WINEVENT_SKIPOWNPROCESS);
                self.location_pid = explorer_pid;
            }
        }
    }

    pub fn clear_watch(&mut self) {
        WATCHED.with(|w| w.set([std::ptr::null_mut(); 2]));
        self.unhook_location();
    }

    fn unhook_location(&mut self) {
        if !self.location.is_null() {
            // SAFETY: hook handle we own.
            unsafe {
                UnhookWinEvent(self.location);
            }
            self.location = std::ptr::null_mut();
        }
        self.location_pid = 0;
    }

    pub fn uninstall(&mut self) {
        self.unhook_location();
        if !self.foreground.is_null() {
            // SAFETY: hook handle we own.
            unsafe {
                UnhookWinEvent(self.foreground);
            }
            self.foreground = std::ptr::null_mut();
        }
        TARGET.with(|t| t.set(std::ptr::null_mut()));
    }
}

impl Drop for WinEventHooks {
    fn drop(&mut self) {
        self.uninstall();
    }
}
