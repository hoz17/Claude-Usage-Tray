//! DPI awareness and DPI-scaled system fonts.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{CreateFontIndirectW, DeleteObject, HFONT, HMONITOR, LOGFONTW};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, GetSystemMetricsForDpi, SetProcessDpiAwarenessContext,
    SystemParametersInfoForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{NONCLIENTMETRICSW, SM_CXSMICON, SPI_GETNONCLIENTMETRICS};

use crate::taskbar::geometry::scale;

pub const ANTIALIASED_QUALITY: u8 = 4;
pub const CLEARTYPE_QUALITY: u8 = 5;

/// Per-monitor-v2 awareness. The manifest already requests it; this is the
/// fallback when the manifest is missing (the call fails harmlessly if the
/// awareness was already set).
pub fn enable_per_monitor_awareness() -> bool {
    // SAFETY: plain call with a predefined pseudo-handle.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) != 0 }
}

pub fn window_dpi(hwnd: HWND) -> u32 {
    // SAFETY: returns 0 for invalid windows.
    let d = unsafe { GetDpiForWindow(hwnd) };
    if d == 0 {
        96
    } else {
        d
    }
}

pub fn monitor_dpi(monitor: HMONITOR) -> u32 {
    let (mut x, mut y) = (0u32, 0u32);
    // SAFETY: valid out-pointers.
    let hr = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) };
    if hr < 0 || x == 0 {
        96
    } else {
        x
    }
}

/// Small icon size (tray icons) at a DPI.
pub fn small_icon_size(dpi: u32) -> i32 {
    // SAFETY: plain call.
    let s = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) };
    if s <= 0 {
        scale(16, dpi)
    } else {
        s
    }
}

fn face(name: &str) -> [u16; 32] {
    let mut out = [0u16; 32];
    for (i, u) in name.encode_utf16().take(31).enumerate() {
        out[i] = u;
    }
    out
}

/// The system "message" font (Segoe UI 9 pt by default) at a DPI.
pub fn message_logfont(dpi: u32) -> LOGFONTW {
    // SAFETY: zeroed POD struct; cbSize set before the call.
    unsafe {
        let mut ncm: NONCLIENTMETRICSW = std::mem::zeroed();
        ncm.cbSize = std::mem::size_of::<NONCLIENTMETRICSW>() as u32;
        let ok = SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS,
            ncm.cbSize,
            &mut ncm as *mut _ as *mut c_void,
            0,
            dpi,
        );
        if ok != 0 && ncm.lfMessageFont.lfHeight != 0 {
            return ncm.lfMessageFont;
        }
        let mut lf: LOGFONTW = std::mem::zeroed();
        lf.lfHeight = -scale(12, dpi);
        lf.lfWeight = 400;
        lf.lfFaceName = face("Segoe UI");
        lf
    }
}

/// Owned HFONT.
pub struct Font(pub HFONT);

impl Font {
    /// Creates a font from the message font: `weight` (400 normal, 600
    /// semibold), `quality`, and a size factor in percent.
    pub fn from_message_font(dpi: u32, weight: i32, quality: u8, size_pct: i32) -> Option<Font> {
        let mut lf = message_logfont(dpi);
        lf.lfWeight = weight;
        lf.lfQuality = quality;
        lf.lfHeight = (lf.lfHeight * size_pct) / 100;
        // SAFETY: valid LOGFONTW.
        let h = unsafe { CreateFontIndirectW(&lf) };
        if h.is_null() {
            None
        } else {
            Some(Font(h))
        }
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: we own the font and it is no longer selected anywhere.
            unsafe {
                DeleteObject(self.0);
            }
        }
    }
}
