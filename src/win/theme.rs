//! Taskbar theme detection and colour palettes.
//!
//! Windows 10/11 use `SystemUsesLightTheme` (the "Windows mode") for the
//! taskbar: 0 = dark taskbar (light text), 1 = light taskbar (dark text). With
//! "accent colour on taskbar" the taskbar stays dark enough for white text.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

use crate::win::wide;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Theme {
    pub light_taskbar: bool,
}

/// Colours of the taskbar widget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WidgetPalette {
    pub text: Rgb,
    pub warning: Rgb,
    pub critical: Rgb,
    pub label_alpha: u8,
    pub value_alpha: u8,
    pub separator_alpha: u8,
    pub placeholder_alpha: u8,
    /// Hover highlight (colour, alpha).
    pub hover: (Rgb, u8),
    /// Opacity factor (0-255) applied to everything when data is stale.
    pub dimmed_alpha: u8,
}

/// Colours of the detail popup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PopupPalette {
    pub background: Rgb,
    pub border: Rgb,
    pub text: Rgb,
    pub muted: Rgb,
    pub track: Rgb,
    pub bar: Rgb,
    pub warning: Rgb,
    pub critical: Rgb,
}

fn read_dword(subkey: &str, value: &str) -> Option<u32> {
    let k = wide(subkey);
    let v = wide(value);
    let mut data: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: valid buffers.
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            k.as_ptr(),
            v.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            &mut data as *mut u32 as *mut c_void,
            &mut size,
        )
    };
    (rc == ERROR_SUCCESS).then_some(data)
}

impl Theme {
    pub fn current() -> Theme {
        let light = read_dword(
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "SystemUsesLightTheme",
        )
        .unwrap_or(0)
            != 0;
        Theme {
            light_taskbar: light,
        }
    }

    pub fn widget_palette(&self) -> WidgetPalette {
        if self.light_taskbar {
            WidgetPalette {
                text: Rgb(0, 0, 0),
                warning: Rgb(0xA8, 0x5A, 0x00),
                critical: Rgb(0xC4, 0x2B, 0x1C),
                label_alpha: 190,
                value_alpha: 255,
                separator_alpha: 90,
                placeholder_alpha: 150,
                hover: (Rgb(0, 0, 0), 20),
                dimmed_alpha: 140,
            }
        } else {
            WidgetPalette {
                text: Rgb(255, 255, 255),
                warning: Rgb(0xFF, 0xC8, 0x57),
                critical: Rgb(0xFF, 0x6B, 0x6B),
                label_alpha: 200,
                value_alpha: 255,
                separator_alpha: 100,
                placeholder_alpha: 170,
                hover: (Rgb(255, 255, 255), 26),
                dimmed_alpha: 140,
            }
        }
    }

    pub fn popup_palette(&self) -> PopupPalette {
        if self.light_taskbar {
            PopupPalette {
                background: Rgb(0xF9, 0xF9, 0xF9),
                border: Rgb(0xCC, 0xCC, 0xCC),
                text: Rgb(0x1A, 0x1A, 0x1A),
                muted: Rgb(0x60, 0x60, 0x60),
                track: Rgb(0xE0, 0xE0, 0xE0),
                bar: Rgb(0x00, 0x5F, 0xB8),
                warning: Rgb(0xA8, 0x5A, 0x00),
                critical: Rgb(0xC4, 0x2B, 0x1C),
            }
        } else {
            PopupPalette {
                background: Rgb(0x20, 0x20, 0x20),
                border: Rgb(0x45, 0x45, 0x45),
                text: Rgb(0xFF, 0xFF, 0xFF),
                muted: Rgb(0xAA, 0xAA, 0xAA),
                track: Rgb(0x40, 0x40, 0x40),
                bar: Rgb(0x60, 0xCD, 0xFF),
                warning: Rgb(0xFF, 0xC8, 0x57),
                critical: Rgb(0xFF, 0x6B, 0x6B),
            }
        }
    }
}
