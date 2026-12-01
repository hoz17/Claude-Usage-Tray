//! Usage data model.

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// One rate-limit window (e.g. the 5-hour session window or the weekly window).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct UsageWindow {
    /// Percentage of the limit already used (0-100; can exceed 100 if the
    /// server reports overage).
    pub used_percent: f32,
    /// `100 - used_percent`, never negative.
    pub remaining_percent: f32,
    /// When the window resets, if known.
    pub reset_at: Option<DateTime<Utc>>,
}

impl UsageWindow {
    /// Builds a window from a used percentage. Returns `None` for NaN/inf.
    /// Negative values are clamped to 0.
    pub fn from_used(used: f64, reset_at: Option<DateTime<Utc>>) -> Option<Self> {
        if !used.is_finite() {
            return None;
        }
        let used = used.max(0.0) as f32;
        Some(Self {
            used_percent: used,
            remaining_percent: (100.0 - used).max(0.0),
            reset_at,
        })
    }

    /// True when the reset time is known and lies in the past, i.e. the shown
    /// percentage no longer describes the current window.
    pub fn has_reset(&self, now: DateTime<Utc>) -> bool {
        matches!(self.reset_at, Some(r) if r <= now)
    }

    /// Time left until the reset (zero if already reset, `None` if unknown).
    pub fn time_until_reset(&self, now: DateTime<Utc>) -> Option<TimeDelta> {
        self.reset_at
            .map(|r| if r > now { r - now } else { TimeDelta::zero() })
    }
}

/// An additional, model- or product-scoped window (detail popup only).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScopedWindow {
    pub label: String,
    pub window: UsageWindow,
}

/// Everything the provider returns for one successful fetch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageSnapshot {
    pub five_hour: Option<UsageWindow>,
    pub weekly: Option<UsageWindow>,
    #[serde(default)]
    pub scoped: Vec<ScopedWindow>,
    #[serde(default)]
    pub subscription_type: Option<String>,
    pub fetched_at: DateTime<Utc>,
    /// Short description of where the data came from (for diagnostics).
    #[serde(default)]
    pub source: String,
}

/// Visual severity of a percentage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Normal,
    Warning,
    Critical,
}

/// Percent thresholds for warning and critical colouring.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thresholds {
    pub warning: f32,
    pub critical: f32,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            warning: 75.0,
            critical: 90.0,
        }
    }
}

impl Thresholds {
    pub fn classify(&self, used_percent: f32) -> Severity {
        if used_percent >= self.critical {
            Severity::Critical
        } else if used_percent >= self.warning {
            Severity::Warning
        } else {
            Severity::Normal
        }
    }
}

/// Last error reported by the provider.
#[derive(Debug, Clone, PartialEq)]
pub struct ErrorInfo {
    /// Stable machine-readable kind (see `UsageError::kind`).
    pub kind: &'static str,
    /// Short human readable message for the UI.
    pub message: String,
    pub at: DateTime<Utc>,
}

/// How trustworthy the currently displayed snapshot is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    /// No data at all.
    Unavailable,
    /// Loaded from `cache.json`; nothing fetched successfully in this session yet.
    Cached,
    /// The last fetch failed or the data is older than expected.
    Stale,
    /// Fresh data from the last fetch.
    Live,
}

/// Mutable usage state owned by the UI thread.
#[derive(Debug, Clone, Default)]
pub struct UsageState {
    pub snapshot: Option<UsageSnapshot>,
    /// True while `snapshot` came from disk and no fetch has succeeded yet.
    pub snapshot_from_cache: bool,
    pub last_attempt_at: Option<DateTime<Utc>>,
    pub last_success_at: Option<DateTime<Utc>>,
    /// Error of the most recent attempt (cleared by a success).
    pub last_error: Option<ErrorInfo>,
    pub in_flight: bool,
    pub consecutive_failures: u32,
}

impl UsageState {
    pub fn with_cached(snapshot: Option<UsageSnapshot>) -> Self {
        Self {
            snapshot_from_cache: snapshot.is_some(),
            snapshot,
            ..Self::default()
        }
    }

    pub fn apply_success(&mut self, snapshot: UsageSnapshot, now: DateTime<Utc>) {
        self.snapshot = Some(snapshot);
        self.snapshot_from_cache = false;
        self.last_attempt_at = Some(now);
        self.last_success_at = Some(now);
        self.last_error = None;
        self.in_flight = false;
        self.consecutive_failures = 0;
    }

    pub fn apply_error(&mut self, kind: &'static str, message: String, now: DateTime<Utc>) {
        self.last_attempt_at = Some(now);
        self.last_error = Some(ErrorInfo {
            kind,
            message,
            at: now,
        });
        self.in_flight = false;
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
    }

    /// Age of the displayed data.
    pub fn data_age(&self, now: DateTime<Utc>) -> Option<TimeDelta> {
        self.snapshot.as_ref().map(|s| now - s.fetched_at)
    }

    /// Decides whether the displayed data is live, stale or cached.
    ///
    /// Data is considered stale when the last attempt failed, or when it is
    /// older than twice the refresh interval (with a 90 s floor so a slow CLI
    /// does not make every value flicker to "stale").
    pub fn freshness(&self, now: DateTime<Utc>, refresh_interval: Duration) -> Freshness {
        let Some(snapshot) = &self.snapshot else {
            return Freshness::Unavailable;
        };
        if self.snapshot_from_cache {
            return Freshness::Cached;
        }
        if self.last_error.is_some() {
            return Freshness::Stale;
        }
        let interval = refresh_interval.as_secs() as i64;
        let max_age = (interval * 2).max(interval + 90);
        if (now - snapshot.fetched_at).num_seconds() > max_age {
            Freshness::Stale
        } else {
            Freshness::Live
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn window_from_used_clamps() {
        let w = UsageWindow::from_used(-5.0, None).unwrap();
        assert_eq!(w.used_percent, 0.0);
        assert_eq!(w.remaining_percent, 100.0);
        let w = UsageWindow::from_used(130.0, None).unwrap();
        assert_eq!(w.used_percent, 130.0);
        assert_eq!(w.remaining_percent, 0.0);
        assert!(UsageWindow::from_used(f64::NAN, None).is_none());
    }

    #[test]
    fn thresholds_classify() {
        let th = Thresholds::default();
        assert_eq!(th.classify(0.0), Severity::Normal);
        assert_eq!(th.classify(74.9), Severity::Normal);
        assert_eq!(th.classify(75.0), Severity::Warning);
        assert_eq!(th.classify(90.0), Severity::Critical);
        assert_eq!(th.classify(150.0), Severity::Critical);
    }

    #[test]
    fn reset_detection() {
        let now = t("2026-12-01T10:00:00Z");
        let w = UsageWindow::from_used(50.0, Some(t("2026-12-01T09:59:59Z"))).unwrap();
        assert!(w.has_reset(now));
        assert_eq!(w.time_until_reset(now), Some(TimeDelta::zero()));
        let w = UsageWindow::from_used(50.0, Some(t("2026-12-01T12:30:00Z"))).unwrap();
        assert!(!w.has_reset(now));
        assert_eq!(w.time_until_reset(now).unwrap().num_minutes(), 150);
        let w = UsageWindow::from_used(50.0, None).unwrap();
        assert!(!w.has_reset(now));
        assert!(w.time_until_reset(now).is_none());
    }

    fn snap(at: &str) -> UsageSnapshot {
        UsageSnapshot {
            five_hour: UsageWindow::from_used(10.0, None),
            weekly: None,
            scoped: vec![],
            subscription_type: None,
            fetched_at: t(at),
            source: "test".into(),
        }
    }

    #[test]
    fn freshness_rules() {
        let iv = Duration::from_secs(60);
        let now = t("2026-12-01T10:00:00Z");
        let mut st = UsageState::default();
        assert_eq!(st.freshness(now, iv), Freshness::Unavailable);

        st = UsageState::with_cached(Some(snap("2026-12-01T09:00:00Z")));
        assert_eq!(st.freshness(now, iv), Freshness::Cached);

        st.apply_success(snap("2026-12-01T09:59:30Z"), now);
        assert_eq!(st.freshness(now, iv), Freshness::Live);

        // 3 minutes old with a 60 s interval: max age is max(120, 150) = 150 s.
        let later = t("2026-12-01T10:03:00Z");
        assert_eq!(st.freshness(later, iv), Freshness::Stale);

        st.apply_success(snap("2026-12-01T10:02:59Z"), later);
        st.apply_error("timeout", "Timed out".into(), later);
        assert_eq!(st.freshness(later, iv), Freshness::Stale);
        assert_eq!(st.consecutive_failures, 1);
        assert!(st.snapshot.is_some(), "error keeps the last good snapshot");
    }
}
