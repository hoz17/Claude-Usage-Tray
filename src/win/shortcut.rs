//! Start Menu shortcuts (`.lnk`) through the shell's `IShellLinkW` COM object.
//!
//! windows-sys has no COM interface wrappers, so the two vtables we need are
//! declared here (layout from `ShObjIdl_core.h` / `ObjIdl.h`).

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows_sys::core::GUID;
use windows_sys::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows_sys::Win32::UI::Shell::{FOLDERID_Programs, SHGetKnownFolderPath};

use crate::win::{from_wide_ptr, wide};

const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
const IID_ISHELLLINKW: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
const IID_IPERSISTFILE: GUID = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);

type HResult = i32;
type Unused = usize;

// Vtable slots we never call still have to be declared to keep the layout.
#[allow(dead_code)]
#[repr(C)]
struct IUnknownVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HResult,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[allow(dead_code)]
#[repr(C)]
struct IShellLinkWVtbl {
    base: IUnknownVtbl,
    get_path: Unused,
    get_id_list: Unused,
    set_id_list: Unused,
    get_description: Unused,
    set_description: unsafe extern "system" fn(*mut c_void, *const u16) -> HResult,
    get_working_directory: Unused,
    set_working_directory: unsafe extern "system" fn(*mut c_void, *const u16) -> HResult,
    get_arguments: Unused,
    set_arguments: unsafe extern "system" fn(*mut c_void, *const u16) -> HResult,
    get_hotkey: Unused,
    set_hotkey: Unused,
    get_show_cmd: Unused,
    set_show_cmd: Unused,
    get_icon_location: Unused,
    set_icon_location: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> HResult,
    set_relative_path: Unused,
    resolve: Unused,
    set_path: unsafe extern "system" fn(*mut c_void, *const u16) -> HResult,
}

#[allow(dead_code)]
#[repr(C)]
struct IPersistFileVtbl {
    base: IUnknownVtbl,
    get_class_id: Unused,
    is_dirty: Unused,
    load: Unused,
    save: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> HResult,
    save_completed: Unused,
    get_cur_file: Unused,
}

/// Owned COM interface pointer (released on drop).
struct ComPtr(*mut c_void);

impl ComPtr {
    unsafe fn vtbl<T>(&self) -> &T {
        &**(self.0 as *const *const T)
    }
}

impl Drop for ComPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: valid interface pointer we own one reference to.
            unsafe {
                (self.vtbl::<IUnknownVtbl>().release)(self.0);
            }
        }
    }
}

/// Initialises COM for the current thread for the guard's lifetime.
struct ComInit(bool);

impl ComInit {
    fn new() -> ComInit {
        // SAFETY: plain call; S_OK/S_FALSE must be balanced by CoUninitialize.
        let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as _) };
        ComInit(hr >= 0)
    }
}

impl Drop for ComInit {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx above.
            unsafe { CoUninitialize() };
        }
    }
}

fn check(hr: HResult, what: &str) -> Result<(), String> {
    if hr >= 0 {
        Ok(())
    } else {
        Err(format!("{what} failed: HRESULT 0x{:08X}", hr as u32))
    }
}

/// A shortcut to create.
pub struct Shortcut<'a> {
    pub target: &'a Path,
    pub arguments: &'a str,
    pub working_dir: &'a Path,
    pub description: &'a str,
    /// Icon file (usually the target itself) and index.
    pub icon: Option<(&'a Path, i32)>,
}

/// Writes `lnk` (overwriting an existing file).
pub fn create(lnk: &Path, s: &Shortcut<'_>) -> Result<(), String> {
    if let Some(dir) = lnk.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let _com = ComInit::new();
    // SAFETY: standard COM usage; every pointer passed is valid for the call
    // and interface pointers are released by `ComPtr`.
    unsafe {
        let mut raw: *mut c_void = std::ptr::null_mut();
        check(
            CoCreateInstance(&CLSID_SHELL_LINK, std::ptr::null_mut(), CLSCTX_INPROC_SERVER, &IID_ISHELLLINKW, &mut raw),
            "CoCreateInstance(ShellLink)",
        )?;
        let link = ComPtr(raw);
        let v = link.vtbl::<IShellLinkWVtbl>();
        let target = wide(&s.target.display().to_string());
        let args = wide(s.arguments);
        let dir = wide(&s.working_dir.display().to_string());
        let desc = wide(s.description);
        check((v.set_path)(link.0, target.as_ptr()), "IShellLinkW::SetPath")?;
        check((v.set_arguments)(link.0, args.as_ptr()), "IShellLinkW::SetArguments")?;
        check((v.set_working_directory)(link.0, dir.as_ptr()), "IShellLinkW::SetWorkingDirectory")?;
        check((v.set_description)(link.0, desc.as_ptr()), "IShellLinkW::SetDescription")?;
        if let Some((icon, index)) = s.icon {
            let icon = wide(&icon.display().to_string());
            check((v.set_icon_location)(link.0, icon.as_ptr(), index), "IShellLinkW::SetIconLocation")?;
        }

        let mut raw_pf: *mut c_void = std::ptr::null_mut();
        check(
            (v.base.query_interface)(link.0, &IID_IPERSISTFILE, &mut raw_pf),
            "QueryInterface(IPersistFile)",
        )?;
        let file = ComPtr(raw_pf);
        let path = wide(&lnk.display().to_string());
        check((file.vtbl::<IPersistFileVtbl>().save)(file.0, path.as_ptr(), 1), "IPersistFile::Save")?;
    }
    Ok(())
}

/// The current user's Start Menu "Programs" folder.
pub fn programs_dir() -> Option<PathBuf> {
    // SAFETY: the returned buffer is freed with CoTaskMemFree.
    unsafe {
        let mut p: *mut u16 = std::ptr::null_mut();
        let hr = SHGetKnownFolderPath(&FOLDERID_Programs, 0, std::ptr::null_mut(), &mut p);
        let result = (hr >= 0 && !p.is_null()).then(|| PathBuf::from(from_wide_ptr(p, 32_768)));
        if !p.is_null() {
            CoTaskMemFree(p as *const c_void);
        }
        result
    }
    .or_else(|| {
        std::env::var_os("APPDATA").map(|a| {
            PathBuf::from(a)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_a_shortcut_file() {
        let dir = std::env::temp_dir().join(format!("cut-lnk-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let lnk = dir.join("Test.lnk");
        let target = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
            .join("System32")
            .join("notepad.exe");
        create(
            &lnk,
            &Shortcut {
                target: &target,
                arguments: "--flag",
                working_dir: &dir,
                description: "test shortcut",
                icon: Some((&target, 0)),
            },
        )
        .unwrap();
        let bytes = std::fs::read(&lnk).unwrap();
        // .lnk header: size 0x4C followed by the ShellLink CLSID.
        assert_eq!(&bytes[..4], &[0x4C, 0, 0, 0]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn programs_folder_exists() {
        let p = programs_dir().unwrap();
        assert!(p.ends_with("Programs"), "{}", p.display());
    }
}
