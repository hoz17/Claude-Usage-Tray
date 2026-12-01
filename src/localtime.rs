//! Local time-zone offset.
//!
//! chrono's `clock` feature (for `chrono::Local`) pulls in `windows-link`,
//! which needs `dlltool` + an assembler on the GNU toolchain. We only need the
//! current UTC offset for display, so we ask Windows directly.

use chrono::{DateTime, FixedOffset, Utc};

/// Current local UTC offset (UTC if it cannot be determined).
pub fn local_offset() -> FixedOffset {
    platform_offset().unwrap_or_else(|| FixedOffset::east_opt(0).expect("zero offset is valid"))
}

/// Current local time.
pub fn now_local() -> DateTime<FixedOffset> {
    Utc::now().with_timezone(&local_offset())
}

#[cfg(windows)]
fn platform_offset() -> Option<FixedOffset> {
    use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    const TIME_ZONE_ID_DAYLIGHT: u32 = 2;
    const TIME_ZONE_ID_INVALID: u32 = u32::MAX;
    // SAFETY: zeroed POD out-struct.
    unsafe {
        let mut tz: TIME_ZONE_INFORMATION = std::mem::zeroed();
        let id = GetTimeZoneInformation(&mut tz);
        if id == TIME_ZONE_ID_INVALID {
            return None;
        }
        // UTC = local + bias (minutes).
        let bias = tz.Bias
            + if id == TIME_ZONE_ID_DAYLIGHT {
                tz.DaylightBias
            } else {
                tz.StandardBias
            };
        FixedOffset::east_opt(-bias * 60)
    }
}

#[cfg(not(windows))]
fn platform_offset() -> Option<FixedOffset> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offset_is_sane() {
        let off = local_offset().local_minus_utc();
        assert!((-14 * 3600..=14 * 3600).contains(&off));
        let _ = now_local();
    }
}
