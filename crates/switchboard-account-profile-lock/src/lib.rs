//! Serialize profile directory updates and notify callers when they must wait.
#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

mod lock_file;
pub use lock_file::{ProfileLockFileError, try_lock_profile_folder};

use std::{
    collections::BTreeMap,
    fs::File,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use switchboard_account_contracts::{
    AccountProfile, AccountProfileId, BusyAccounts, WaitEnd, retry_profile_lock,
};
use tokio::sync::{Mutex as AsyncMutex, Notify, OwnedMutexGuard};

/// Keeps the file and local queue locked until the verified identity is saved.
pub struct ProfileSaveGuard {
    _file: File,
    _queue: OwnedMutexGuard<()>,
}
impl ProfileSaveGuard {
    pub fn new(file: File, queue: OwnedMutexGuard<()>) -> Self {
        Self {
            _file: file,
            _queue: queue,
        }
    }
}

type ProfileQueues = BTreeMap<AccountProfileId, Weak<AsyncMutex<()>>>;

/// Cloned managers share a queue per profile. Only another process should
/// contend for the file lock. Idle queues are reclaimed on the next lookup.
#[derive(Clone, Debug, Default)]
pub struct ProfileLocks {
    queues: Arc<Mutex<ProfileQueues>>,
}

tokio::task_local! {
    static CONTENTION: (Arc<Notify>, WaitEnd);
    static WAIT_REPORT: Box<dyn Fn(&str) + Send + Sync>;
}

impl ProfileLocks {
    pub fn probe_wait_end() -> WaitEnd {
        CONTENTION
            .try_with(|(_, end)| *end)
            .unwrap_or(WaitEnd::UntilFree)
    }

    /// Scope contention to this probe, even when several probes share one task.
    pub async fn observe_contention<F: Future>(
        waiting: Arc<Notify>,
        end: WaitEnd,
        work: F,
    ) -> F::Output {
        CONTENTION.scope((waiting, end), work).await
    }

    /// Say that this probe waits for something other than the lock, such as a program that
    /// is starting. Another account can then be used meanwhile.
    pub fn report_waiting() {
        let _nobody_observes = CONTENTION.try_with(|(signal, _)| signal.notify_one());
    }

    pub async fn with_wait_reporter<F: Future>(
        report: impl Fn(&str) + Send + Sync + 'static,
        work: F,
    ) -> F::Output {
        WAIT_REPORT.scope(Box::new(report), work).await
    }

    pub async fn acquire<T, E, F, S>(
        &self,
        profile: &AccountProfile,
        end: WaitEnd,
        attempt: impl FnMut() -> F,
        busy: impl Fn(&E) -> bool,
        sleep: impl Fn(Duration) -> S,
    ) -> Result<(T, OwnedMutexGuard<()>), E>
    where
        E: From<BusyAccounts>,
        F: Future<Output = Result<T, E>>,
        S: Future<Output = ()>,
    {
        let queue = {
            let mut queues = self
                .queues
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            queues.retain(|_, queue| queue.strong_count() > 0);
            let entry = queues.entry(profile.profile_id).or_default();
            entry.upgrade().unwrap_or_else(|| {
                let queue = Arc::new(AsyncMutex::new(()));
                *entry = Arc::downgrade(&queue);
                queue
            })
        };
        let first_wait = Notify::new();
        let waiting = || {
            first_wait.notify_one();
            Self::report_waiting();
        };
        let work = async {
            let guard = match queue.clone().try_lock_owned() {
                Ok(guard) => guard,
                Err(_) => {
                    waiting();
                    queue.lock_owned().await
                }
            };
            let result = retry_profile_lock(attempt, busy, waiting, &sleep).await?;
            Ok((result, guard))
        };
        tokio::pin!(work);
        tokio::select! {
            biased;
            result = &mut work => return result,
            () = first_wait.notified() => {}
        }
        // A healthy holder finishes a 15-second check and a file sync in
        // under 30 seconds. Twice that indicates a stuck updater.
        const STUCK_UPDATE: Duration = Duration::from_secs(60);
        let deadline = async {
            match end {
                WaitEnd::OneMinute => sleep(STUCK_UPDATE).await,
                WaitEnd::UntilFree => std::future::pending().await,
            }
        };
        let notice = sleep(Duration::from_secs(10));
        tokio::pin!(deadline, notice);
        let mut reported = false;
        loop {
            tokio::select! {
                biased;
                () = &mut notice, if !reported => {
                    reported = true;
                    let mut message = format!("Waiting: this account is being updated. {:?}", profile.harness);
                    let label = profile.label.as_str();
                    if !label.contains('@') {
                        message.push(' ');
                        message.push_str(label);
                    }
                    if WAIT_REPORT.try_with(|report| report(&message)).is_err() {
                        tracing::info!("{message}");
                    }
                }
                () = &mut deadline => return Err(BusyAccounts::one(profile.label.clone()).into()),
                result = &mut work => return result,
            }
        }
    }
}

#[cfg(test)]
mod lib_test;
