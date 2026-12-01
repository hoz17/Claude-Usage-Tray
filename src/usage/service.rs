//! Background usage service: owns the provider on a worker thread so the UI
//! thread never blocks on a child process.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use crate::models::UsageSnapshot;
use crate::usage::provider::{ProviderInfo, UsageError, UsageProvider};

/// Why a fetch was started (for logs and for "manual refresh" feedback).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchReason {
    Startup,
    Scheduled,
    Retry,
    Manual,
}

/// Results delivered back to the UI thread.
#[derive(Debug)]
pub enum WorkerEvent {
    Fetched {
        result: Result<UsageSnapshot, UsageError>,
        reason: FetchReason,
        elapsed: Duration,
    },
    Detected(Result<ProviderInfo, UsageError>),
}

enum Job {
    Fetch(FetchReason),
    Detect,
}

/// Callback used by the worker to hand events to the UI thread (the app posts
/// a window message from it).
pub type EventSink = Box<dyn Fn(WorkerEvent) + Send + 'static>;

pub struct UsageService {
    tx: Option<Sender<Job>>,
    provider_name: &'static str,
}

impl UsageService {
    pub fn start(provider: Box<dyn UsageProvider>, sink: EventSink) -> std::io::Result<Self> {
        let provider_name = provider.name();
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("usage-worker".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    match job {
                        Job::Fetch(reason) => {
                            let started = Instant::now();
                            let result = catch_unwind(AssertUnwindSafe(|| provider.fetch_usage()))
                                .unwrap_or_else(|_| {
                                    Err(UsageError::Protocol("usage provider panicked".into()))
                                });
                            sink(WorkerEvent::Fetched {
                                result,
                                reason,
                                elapsed: started.elapsed(),
                            });
                        }
                        Job::Detect => {
                            let result = catch_unwind(AssertUnwindSafe(|| provider.detect()))
                                .unwrap_or_else(|_| {
                                    Err(UsageError::Protocol("provider detection panicked".into()))
                                });
                            sink(WorkerEvent::Detected(result));
                        }
                    }
                }
            })?;
        Ok(Self {
            tx: Some(tx),
            provider_name,
        })
    }

    pub fn provider_name(&self) -> &'static str {
        self.provider_name
    }

    /// Queues a fetch. The caller is responsible for not queueing a second
    /// fetch while one is in flight.
    pub fn fetch(&self, reason: FetchReason) -> bool {
        self.send(Job::Fetch(reason))
    }

    pub fn detect(&self) -> bool {
        self.send(Job::Detect)
    }

    fn send(&self, job: Job) -> bool {
        self.tx.as_ref().map(|t| t.send(job).is_ok()).unwrap_or(false)
    }

    /// Stops accepting jobs; the worker exits after its current job. We do
    /// not join: a running child is killed by its job object when the process
    /// exits.
    pub fn stop(&mut self) {
        self.tx = None;
    }
}

/// Upper bound for the error back-off.
pub const MAX_BACKOFF: Duration = Duration::from_secs(15 * 60);

/// Delay before the next attempt after `failures` consecutive failures:
/// `base * 2^failures`, at least `base`, at most 15 minutes (but never less
/// than `base` itself).
pub fn backoff_delay(base: Duration, failures: u32) -> Duration {
    if failures == 0 {
        return base;
    }
    let base_secs = base.as_secs().max(15);
    let factor = 1u64 << failures.min(10);
    Duration::from_secs(base_secs.saturating_mul(factor))
        .min(MAX_BACKOFF)
        .max(base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::UsageWindow;
    use chrono::Utc;
    use std::sync::mpsc::channel;

    #[test]
    fn backoff_grows_and_caps() {
        let base = Duration::from_secs(60);
        assert_eq!(backoff_delay(base, 0), base);
        assert_eq!(backoff_delay(base, 1), Duration::from_secs(120));
        assert_eq!(backoff_delay(base, 2), Duration::from_secs(240));
        assert_eq!(backoff_delay(base, 3), Duration::from_secs(480));
        assert_eq!(backoff_delay(base, 4), MAX_BACKOFF);
        assert_eq!(backoff_delay(base, 40), MAX_BACKOFF);
        // Long intervals are never shortened by the cap logic.
        let long = Duration::from_secs(1200);
        assert_eq!(backoff_delay(long, 3), long);
        // Very short intervals start from 15 s.
        assert_eq!(backoff_delay(Duration::from_secs(5), 1), Duration::from_secs(30));
    }

    struct FakeProvider {
        fail: bool,
    }

    impl UsageProvider for FakeProvider {
        fn name(&self) -> &'static str {
            "fake"
        }
        fn fetch_usage(&self) -> Result<UsageSnapshot, UsageError> {
            if self.fail {
                return Err(UsageError::CliNotFound);
            }
            Ok(UsageSnapshot {
                five_hour: UsageWindow::from_used(1.0, None),
                weekly: UsageWindow::from_used(2.0, None),
                scoped: vec![],
                subscription_type: None,
                fetched_at: Utc::now(),
                source: "fake".into(),
            })
        }
        fn detect(&self) -> Result<ProviderInfo, UsageError> {
            panic!("detect panics on purpose");
        }
    }

    #[test]
    fn worker_delivers_results_and_survives_panics() {
        let (tx, rx) = channel();
        let tx = std::sync::Mutex::new(tx);
        let svc = UsageService::start(
            Box::new(FakeProvider { fail: false }),
            Box::new(move |ev| {
                let _ = tx.lock().unwrap().send(ev);
            }),
        )
        .unwrap();
        assert_eq!(svc.provider_name(), "fake");
        assert!(svc.detect());
        assert!(svc.fetch(FetchReason::Manual));
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            WorkerEvent::Detected(Err(UsageError::Protocol(_))) => {}
            other => panic!("unexpected {other:?}"),
        }
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            WorkerEvent::Fetched {
                result: Ok(s),
                reason: FetchReason::Manual,
                ..
            } => assert_eq!(s.weekly.unwrap().used_percent, 2.0),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn worker_reports_errors() {
        let (tx, rx) = channel();
        let tx = std::sync::Mutex::new(tx);
        let svc = UsageService::start(
            Box::new(FakeProvider { fail: true }),
            Box::new(move |ev| {
                let _ = tx.lock().unwrap().send(ev);
            }),
        )
        .unwrap();
        svc.fetch(FetchReason::Scheduled);
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            WorkerEvent::Fetched {
                result: Err(UsageError::CliNotFound),
                ..
            } => {}
            other => panic!("unexpected {other:?}"),
        }
    }
}
