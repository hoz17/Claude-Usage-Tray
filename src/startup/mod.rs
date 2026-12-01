//! "Run at Windows startup" via `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
//!
//! Per-user, no administrator rights needed. Also honours Task Manager's
//! "Disabled" flag (`...\Explorer\StartupApproved\Run`): an entry disabled
//! there is reported as disabled, and enabling from the app clears that flag.

use std::path::Path;

/// Argument that marks a launch from the Run key.
pub const AUTOSTART_ARG: &str = "--autostart";

/// Command line written to the Run key: `"C:\path\ClaudeUsageTray.exe" --autostart`.
pub fn build_command(exe: &Path) -> String {
    format!("\"{}\" {}", exe.display(), AUTOSTART_ARG)
}

/// Extracts the executable path from a Run command line (quoted or not).
pub fn command_executable(command: &str) -> Option<String> {
    let c = command.trim();
    if let Some(rest) = c.strip_prefix('"') {
        let end = rest.find('"')?;
        Some(rest[..end].to_string())
    } else {
        // Unquoted: everything up to ".exe" (paths may contain spaces).
        let lower = c.to_ascii_lowercase();
        match lower.find(".exe") {
            Some(i) => Some(c[..i + 4].to_string()),
            None => c.split_whitespace().next().map(str::to_string),
        }
    }
}

/// True if `command` launches `exe` (case-insensitive path comparison).
pub fn command_points_to(command: &str, exe: &Path) -> bool {
    command_executable(command)
        .map(|p| p.eq_ignore_ascii_case(&exe.display().to_string()))
        .unwrap_or(false)
}

/// Interprets a `StartupApproved\Run` binary value: first byte even
/// (0x02, 0x06) = enabled, odd (0x03, 0x07) = disabled by the user.
pub fn approved_flag_is_enabled(data: &[u8]) -> bool {
    match data.first() {
        Some(b) => b & 1 == 0,
        None => true,
    }
}

/// State of the startup entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartupState {
    Disabled,
    /// Enabled; `matches_exe` is false if it points to another location.
    Enabled { matches_exe: bool },
    /// The Run entry exists but Task Manager marked it disabled.
    DisabledByUser,
}

impl StartupState {
    pub fn is_enabled(&self) -> bool {
        matches!(self, StartupState::Enabled { .. })
    }
}

#[cfg(windows)]
pub use registry::{StartupRegistry, APPROVED_KEY, RUN_KEY};

#[cfg(windows)]
mod registry {
    use super::*;
    use crate::win::registry::{delete_value, read_binary, read_string, write_string};

    pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    pub const APPROVED_KEY: &str =
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

    /// Registry-backed startup manager. Key paths are configurable so tests
    /// can use a scratch key instead of the real Run key.
    #[derive(Debug, Clone)]
    pub struct StartupRegistry {
        pub run_key: String,
        pub approved_key: Option<String>,
        pub value_name: String,
    }

    impl StartupRegistry {
        pub fn current_user() -> Self {
            Self {
                run_key: RUN_KEY.to_string(),
                approved_key: Some(APPROVED_KEY.to_string()),
                value_name: crate::APP_NAME.to_string(),
            }
        }

        pub fn state(&self, exe: &Path) -> Result<StartupState, String> {
            let Some(command) = read_string(&self.run_key, &self.value_name)? else {
                return Ok(StartupState::Disabled);
            };
            if let Some(key) = &self.approved_key {
                if let Some(data) = read_binary(key, &self.value_name)? {
                    if !approved_flag_is_enabled(&data) {
                        return Ok(StartupState::DisabledByUser);
                    }
                }
            }
            Ok(StartupState::Enabled {
                matches_exe: command_points_to(&command, exe),
            })
        }

        pub fn enable(&self, exe: &Path) -> Result<(), String> {
            write_string(&self.run_key, &self.value_name, &build_command(exe))?;
            if let Some(key) = &self.approved_key {
                delete_value(key, &self.value_name)?;
            }
            Ok(())
        }

        pub fn disable(&self) -> Result<(), String> {
            delete_value(&self.run_key, &self.value_name)?;
            if let Some(key) = &self.approved_key {
                delete_value(key, &self.value_name)?;
            }
            Ok(())
        }

        /// If a Run entry exists (enabled or disabled in Task Manager), make
        /// it point to `exe` without changing its enabled state. Returns
        /// whether an entry existed.
        pub fn repoint_if_present(&self, exe: &Path) -> Result<bool, String> {
            if read_string(&self.run_key, &self.value_name)?.is_none() {
                return Ok(false);
            }
            write_string(&self.run_key, &self.value_name, &build_command(exe))?;
            Ok(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn command_building_and_parsing() {
        let exe = PathBuf::from(r"C:\Program Files\Claude Usage Tray\ClaudeUsageTray.exe");
        let cmd = build_command(&exe);
        assert_eq!(
            cmd,
            r#""C:\Program Files\Claude Usage Tray\ClaudeUsageTray.exe" --autostart"#
        );
        assert_eq!(
            command_executable(&cmd).as_deref(),
            Some(r"C:\Program Files\Claude Usage Tray\ClaudeUsageTray.exe")
        );
        assert!(command_points_to(&cmd, &exe));
        assert!(command_points_to(
            &cmd.to_uppercase().replace("--AUTOSTART", "--autostart"),
            &exe
        ));
        assert!(!command_points_to(&cmd, Path::new(r"C:\other\ClaudeUsageTray.exe")));
        assert_eq!(
            command_executable(r"C:\Program Files\x\app.exe --flag").as_deref(),
            Some(r"C:\Program Files\x\app.exe")
        );
        assert!(command_executable("\"unterminated").is_none());
    }

    #[test]
    fn approved_flags() {
        assert!(approved_flag_is_enabled(&[0x02, 0, 0]));
        assert!(approved_flag_is_enabled(&[0x06]));
        assert!(!approved_flag_is_enabled(&[0x03, 0, 0]));
        assert!(!approved_flag_is_enabled(&[0x07]));
        assert!(approved_flag_is_enabled(&[]));
    }

    #[cfg(windows)]
    #[test]
    fn registry_roundtrip_on_scratch_key() {
        use crate::win::registry::{delete_tree, read_string, write_binary};
        let base = format!(r"Software\ClaudeUsageTray.Tests\{}", std::process::id());
        let reg = StartupRegistry {
            run_key: format!(r"{base}\Run"),
            approved_key: Some(format!(r"{base}\Approved")),
            value_name: "ClaudeUsageTrayTest".into(),
        };
        let exe = PathBuf::from(r"C:\Tools\ClaudeUsageTray.exe");

        assert_eq!(reg.state(&exe).unwrap(), StartupState::Disabled);
        assert!(!reg.repoint_if_present(&exe).unwrap(), "nothing to re-point");
        reg.enable(&exe).unwrap();
        assert_eq!(reg.state(&exe).unwrap(), StartupState::Enabled { matches_exe: true });
        let moved = PathBuf::from(r"D:\moved\ClaudeUsageTray.exe");
        assert_eq!(reg.state(&moved).unwrap(), StartupState::Enabled { matches_exe: false });
        assert!(reg.repoint_if_present(&moved).unwrap());
        assert_eq!(reg.state(&moved).unwrap(), StartupState::Enabled { matches_exe: true });
        reg.enable(&exe).unwrap();
        assert_eq!(
            read_string(&reg.run_key, &reg.value_name).unwrap().as_deref(),
            Some(r#""C:\Tools\ClaudeUsageTray.exe" --autostart"#)
        );

        // Simulate Task Manager "Disable".
        write_binary(
            reg.approved_key.as_ref().unwrap(),
            &reg.value_name,
            &[3u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        )
        .unwrap();
        assert_eq!(reg.state(&exe).unwrap(), StartupState::DisabledByUser);
        // Re-pointing keeps the user's "disabled" choice.
        reg.repoint_if_present(&moved).unwrap();
        assert_eq!(reg.state(&moved).unwrap(), StartupState::DisabledByUser);
        // Enabling from the app clears the Task Manager flag.
        reg.enable(&exe).unwrap();
        assert!(reg.state(&exe).unwrap().is_enabled());

        reg.disable().unwrap();
        assert_eq!(reg.state(&exe).unwrap(), StartupState::Disabled);
        // Disabling twice is fine.
        reg.disable().unwrap();
        delete_tree(&format!(r"Software\ClaudeUsageTray.Tests\{}", std::process::id())).unwrap();
    }
}
