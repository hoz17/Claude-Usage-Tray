//! GDI helpers: 32-bit DIBs and premultiplied-alpha text compositing for the
//! layered widget window.

use std::ffi::c_void;

use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC,
    GetTextExtentPoint32W, GetTextMetricsW, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
    TextOutW, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP, HDC, HFONT, HGDIOBJ,
    TEXTMETRICW, TRANSPARENT,
};
use windows_sys::Win32::Foundation::SIZE;

use crate::taskbar::geometry::Size;
use crate::win::theme::Rgb;

/// Top-down 32-bpp DIB section.
pub struct Dib {
    pub bitmap: HBITMAP,
    bits: *mut u32,
    pub width: i32,
    pub height: i32,
}

impl Dib {
    pub fn new(hdc: HDC, width: i32, height: i32) -> Option<Dib> {
        if width <= 0 || height <= 0 {
            return None;
        }
        // SAFETY: zeroed POD header; out-pointer for the bits.
        unsafe {
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0, // BI_RGB
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                return None;
            }
            Some(Dib {
                bitmap,
                bits: bits as *mut u32,
                width,
                height,
            })
        }
    }

    /// Pixel buffer (BGRA as little-endian u32: `0xAARRGGBB`). Call
    /// `GdiFlush` before reading pixels GDI has drawn.
    pub fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: the DIB owns width*height u32 pixels for its lifetime.
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize) }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        // SAFETY: we own the bitmap; callers deselect it before dropping.
        unsafe {
            DeleteObject(self.bitmap);
        }
    }
}

/// Memory DC compatible with the screen; restores the original bitmap and
/// font on drop.
pub struct MemDc {
    pub hdc: HDC,
    original_bitmap: HGDIOBJ,
    original_font: HGDIOBJ,
}

impl MemDc {
    pub fn new() -> Option<MemDc> {
        // SAFETY: NULL = screen-compatible DC.
        let hdc = unsafe { CreateCompatibleDC(std::ptr::null_mut()) };
        if hdc.is_null() {
            None
        } else {
            Some(MemDc {
                hdc,
                original_bitmap: std::ptr::null_mut(),
                original_font: std::ptr::null_mut(),
            })
        }
    }

    pub fn select_bitmap(&mut self, bmp: HBITMAP) {
        // SAFETY: valid DC and bitmap.
        let old = unsafe { SelectObject(self.hdc, bmp) };
        if self.original_bitmap.is_null() {
            self.original_bitmap = old;
        }
    }

    pub fn select_font(&mut self, font: HFONT) {
        // SAFETY: valid DC and font.
        let old = unsafe { SelectObject(self.hdc, font) };
        if self.original_font.is_null() {
            self.original_font = old;
        }
    }

    /// Size of `text` with the currently selected font.
    pub fn text_size(&self, text: &str) -> Size {
        let u = super::utf16(text);
        let mut sz = SIZE { cx: 0, cy: 0 };
        // SAFETY: valid buffer and length.
        unsafe {
            GetTextExtentPoint32W(self.hdc, u.as_ptr(), u.len() as i32, &mut sz);
        }
        Size::new(sz.cx, sz.cy)
    }

    /// (height, ascent) of the currently selected font.
    pub fn font_metrics(&self) -> (i32, i32) {
        // SAFETY: zeroed POD out-struct.
        unsafe {
            let mut tm: TEXTMETRICW = std::mem::zeroed();
            GetTextMetricsW(self.hdc, &mut tm);
            (tm.tmHeight, tm.tmAscent)
        }
    }

    /// Draws white text (used as a coverage mask) at (x, y).
    pub fn draw_mask_text(&self, x: i32, y: i32, text: &str) {
        let u = super::utf16(text);
        // SAFETY: valid DC and buffer.
        unsafe {
            SetBkMode(self.hdc, TRANSPARENT as i32);
            SetTextColor(self.hdc, super::rgb(255, 255, 255));
            TextOutW(self.hdc, x, y, u.as_ptr(), u.len() as i32);
        }
    }

    /// Flushes batched GDI drawing so DIB pixels can be read.
    pub fn flush(&self) {
        // SAFETY: plain call.
        unsafe {
            GdiFlush();
        }
    }
}

impl Drop for MemDc {
    fn drop(&mut self) {
        // SAFETY: restore what was selected originally, then delete the DC.
        unsafe {
            if !self.original_bitmap.is_null() {
                SelectObject(self.hdc, self.original_bitmap);
            }
            if !self.original_font.is_null() {
                SelectObject(self.hdc, self.original_font);
            }
            DeleteDC(self.hdc);
        }
    }
}

/// Screen DC for `UpdateLayeredWindow`; released on drop.
pub struct ScreenDc(pub HDC);

impl ScreenDc {
    pub fn get() -> ScreenDc {
        // SAFETY: NULL = whole screen.
        ScreenDc(unsafe { GetDC(std::ptr::null_mut()) })
    }
}

impl Drop for ScreenDc {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: releasing the DC we got.
            unsafe {
                ReleaseDC(std::ptr::null_mut(), self.0);
            }
        }
    }
}

/// Premultiplied BGRA pixel.
pub fn premultiplied(color: Rgb, alpha: u8) -> u32 {
    let a = alpha as u32;
    let r = color.0 as u32 * a / 255;
    let g = color.1 as u32 * a / 255;
    let b = color.2 as u32 * a / 255;
    (a << 24) | (r << 16) | (g << 8) | b
}

/// Composites `color` at `coverage * alpha` over a premultiplied pixel.
pub fn composite(dst: u32, coverage: u8, color: Rgb, alpha: u8) -> u32 {
    let a = coverage as u32 * alpha as u32 / 255;
    if a == 0 {
        return dst;
    }
    let src = premultiplied(color, a as u8);
    let inv = 255 - a;
    let ch = |v: u32, shift: u32| (v >> shift) & 0xFF;
    let mix = |shift: u32| (ch(src, shift) + ch(dst, shift) * inv / 255).min(255);
    (mix(24) << 24) | (mix(16) << 16) | (mix(8) << 8) | mix(0)
}

/// Text coverage of a mask pixel drawn white-on-black with grayscale AA.
pub fn coverage(mask_pixel: u32) -> u8 {
    let r = (mask_pixel >> 16) & 0xFF;
    let g = (mask_pixel >> 8) & 0xFF;
    let b = mask_pixel & 0xFF;
    r.max(g).max(b) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiply() {
        assert_eq!(premultiplied(Rgb(255, 255, 255), 255), 0xFFFF_FFFF);
        assert_eq!(premultiplied(Rgb(255, 0, 0), 128), 0x8080_0000);
        assert_eq!(premultiplied(Rgb(10, 20, 30), 0), 0);
    }

    #[test]
    fn compositing() {
        let bg = premultiplied(Rgb(0, 0, 0), 1);
        // Full coverage, opaque white over a near-transparent background.
        assert_eq!(composite(bg, 255, Rgb(255, 255, 255), 255), 0xFFFF_FFFF);
        // No coverage leaves the pixel alone.
        assert_eq!(composite(bg, 0, Rgb(255, 255, 255), 255), bg);
        // Half coverage of white over transparent: ~50 % alpha, premultiplied.
        let half = composite(0, 128, Rgb(255, 255, 255), 255);
        assert_eq!(half >> 24, 128);
        assert_eq!((half >> 16) & 0xFF, 128);
        assert_eq!(coverage(0x00_40_80_20), 0x80);
    }
}
