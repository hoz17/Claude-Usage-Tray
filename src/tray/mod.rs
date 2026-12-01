//! Notification-area (system tray) icon.
//!
//! The icon is generated at runtime: two small vertical meters (5-hour and
//! weekly usage) coloured by severity, sized for the taskbar's DPI.

pub mod icon;

#[cfg(windows)]
pub mod menu;

#[cfg(windows)]
pub use self::tray_icon::TrayIcon;

#[cfg(windows)]
mod tray_icon {
    use super::icon::{render_icon, IconKey};
    use crate::win::msg::WM_APP_TRAY;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
    use windows_sys::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
        NOTIFYICONDATAW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, HICON, ICONINFO};

    const ICON_ID: u32 = 1;

    pub struct TrayIcon {
        hwnd: HWND,
        added: bool,
        icon: HICON,
        icon_key: Option<IconKey>,
        tip: String,
    }

    impl TrayIcon {
        pub fn new(hwnd: HWND) -> Self {
            Self {
                hwnd,
                added: false,
                icon: std::ptr::null_mut(),
                icon_key: None,
                tip: String::new(),
            }
        }

        pub fn is_added(&self) -> bool {
            self.added
        }

        fn data(&self) -> NOTIFYICONDATAW {
            // SAFETY: zeroed POD; all fields set below are plain values.
            let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = self.hwnd;
            nid.uID = ICON_ID;
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            nid.uCallbackMessage = WM_APP_TRAY;
            nid.hIcon = self.icon;
            for (i, u) in self.tip.encode_utf16().take(nid.szTip.len() - 1).enumerate() {
                nid.szTip[i] = u;
            }
            nid
        }

        /// Updates icon and tooltip; adds the icon if it is not shown yet.
        /// Returns false if the shell refused (Explorer not running).
        pub fn update(&mut self, key: IconKey, tip: &str) -> bool {
            let mut changed = false;
            if self.icon_key != Some(key) || self.icon.is_null() {
                if let Some(new_icon) = create_icon(&key) {
                    let old = std::mem::replace(&mut self.icon, new_icon);
                    if !old.is_null() {
                        // SAFETY: icon we created; the shell copies icons.
                        unsafe {
                            DestroyIcon(old);
                        }
                    }
                    self.icon_key = Some(key);
                    changed = true;
                }
            }
            if self.tip != tip {
                self.tip = tip.to_string();
                changed = true;
            }
            if !self.added {
                return self.add();
            }
            if changed {
                let nid = self.data();
                // SAFETY: valid NOTIFYICONDATAW.
                if unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) } == 0 {
                    // The icon vanished (Explorer restarted); try to re-add.
                    self.added = false;
                    return self.add();
                }
            }
            true
        }

        fn add(&mut self) -> bool {
            if self.icon.is_null() {
                return false;
            }
            let nid = self.data();
            // SAFETY: valid NOTIFYICONDATAW.
            self.added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) } != 0;
            self.added
        }

        /// After `TaskbarCreated` the old icon is gone; add it again.
        pub fn readd(&mut self) -> bool {
            self.added = false;
            self.add()
        }

        pub fn remove(&mut self) {
            if self.added {
                let nid = self.data();
                // SAFETY: valid NOTIFYICONDATAW.
                unsafe {
                    Shell_NotifyIconW(NIM_DELETE, &nid);
                }
                self.added = false;
            }
        }
    }

    impl Drop for TrayIcon {
        fn drop(&mut self) {
            self.remove();
            if !self.icon.is_null() {
                // SAFETY: icon we created.
                unsafe {
                    DestroyIcon(self.icon);
                }
            }
        }
    }

    fn create_icon(key: &IconKey) -> Option<HICON> {
        let size = key.size.clamp(16, 64);
        let pixels = render_icon(key);
        let hdc = std::ptr::null_mut();
        let mut color = crate::win::gdi::Dib::new(hdc, size, size)?;
        color.pixels().copy_from_slice(&pixels);
        // Monochrome mask, all zero: the alpha channel of the colour bitmap
        // defines transparency. Rows are WORD aligned.
        let row_bytes = (((size + 15) / 16) * 2) as usize;
        let mask_bits = vec![0u8; row_bytes * size as usize];
        // SAFETY: buffer matches the monochrome bitmap layout.
        let mask = unsafe { CreateBitmap(size, size, 1, 1, mask_bits.as_ptr() as *const _) };
        if mask.is_null() {
            return None;
        }
        let info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color.bitmap,
        };
        // SAFETY: both bitmaps are valid; CreateIconIndirect copies them.
        let icon = unsafe { CreateIconIndirect(&info) };
        // SAFETY: mask no longer needed (the colour DIB is freed by its Drop).
        unsafe {
            DeleteObject(mask);
        }
        drop(color);
        (!icon.is_null()).then_some(icon)
    }
}
