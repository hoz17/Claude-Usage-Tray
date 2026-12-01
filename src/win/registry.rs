//! Minimal HKEY_CURRENT_USER registry helpers (startup entry, uninstall entry).

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegOpenKeyExW,
    RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_BINARY, REG_DWORD,
    REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
};

use crate::win::wide;

fn read_raw(subkey: &str, value: &str, flags: u32) -> Result<Option<Vec<u8>>, String> {
    let k = wide(subkey);
    let v = wide(value);
    let mut size: u32 = 0;
    // SAFETY: valid NUL-terminated strings; first call queries the size.
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            k.as_ptr(),
            v.as_ptr(),
            flags,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    };
    if rc == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if rc != ERROR_SUCCESS {
        return Err(format!("RegGetValueW({subkey}\\{value}) failed: {rc}"));
    }
    let mut buf = vec![0u8; size as usize + 2];
    let mut size2 = buf.len() as u32;
    // SAFETY: `buf` has `size2` writable bytes.
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            k.as_ptr(),
            v.as_ptr(),
            flags,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut c_void,
            &mut size2,
        )
    };
    if rc == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if rc != ERROR_SUCCESS {
        return Err(format!("RegGetValueW({subkey}\\{value}) failed: {rc}"));
    }
    buf.truncate(size2 as usize);
    Ok(Some(buf))
}

pub fn read_string(subkey: &str, value: &str) -> Result<Option<String>, String> {
    Ok(read_raw(subkey, value, RRF_RT_REG_SZ)?.map(|bytes| {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .collect();
        String::from_utf16_lossy(&units)
    }))
}

pub fn read_binary(subkey: &str, value: &str) -> Result<Option<Vec<u8>>, String> {
    read_raw(subkey, value, RRF_RT_REG_BINARY)
}

fn write_raw(subkey: &str, value: &str, kind: u32, data: &[u8]) -> Result<(), String> {
    let k = wide(subkey);
    let v = wide(value);
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: out-pointer to a local HKEY; strings are NUL-terminated.
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            k.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            std::ptr::null(),
            &mut key,
            std::ptr::null_mut(),
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(format!("RegCreateKeyExW({subkey}) failed: {rc}"));
    }
    // SAFETY: `key` is open; `data` is a valid byte slice.
    let rc = unsafe { RegSetValueExW(key, v.as_ptr(), 0, kind, data.as_ptr(), data.len() as u32) };
    // SAFETY: closing the key we opened.
    unsafe {
        RegCloseKey(key);
    }
    if rc != ERROR_SUCCESS {
        return Err(format!("RegSetValueExW({subkey}\\{value}) failed: {rc}"));
    }
    Ok(())
}

/// Writes a REG_SZ value (creating the key if needed).
pub fn write_string(subkey: &str, value: &str, data: &str) -> Result<(), String> {
    let bytes: Vec<u8> = wide(data).iter().flat_map(|u| u.to_le_bytes()).collect();
    write_raw(subkey, value, REG_SZ, &bytes)
}

pub fn write_dword(subkey: &str, value: &str, data: u32) -> Result<(), String> {
    write_raw(subkey, value, REG_DWORD, &data.to_le_bytes())
}

pub fn write_binary(subkey: &str, value: &str, data: &[u8]) -> Result<(), String> {
    write_raw(subkey, value, REG_BINARY, data)
}

/// Deletes a value; a missing key or value is not an error.
pub fn delete_value(subkey: &str, value: &str) -> Result<(), String> {
    let k = wide(subkey);
    let v = wide(value);
    // SAFETY: NUL-terminated strings.
    let rc = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr()) };
    if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("RegDeleteKeyValueW({subkey}\\{value}) failed: {rc}"))
    }
}

/// Deletes a key with all its values and subkeys; a missing key is fine.
pub fn delete_tree(subkey: &str) -> Result<(), String> {
    let k = wide(subkey);
    // SAFETY: NUL-terminated string.
    let rc = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, k.as_ptr()) };
    if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("RegDeleteTreeW({subkey}) failed: {rc}"))
    }
}

pub fn key_exists(subkey: &str) -> bool {
    let k = wide(subkey);
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: out-pointer to a local HKEY.
    let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, k.as_ptr(), 0, KEY_READ, &mut key) };
    if rc == ERROR_SUCCESS {
        // SAFETY: closing the key we opened.
        unsafe {
            RegCloseKey(key);
        }
        true
    } else {
        false
    }
}
