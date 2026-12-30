//! A slot has one waiter. Consumers own the work, the registered link grants
//! permission to retry it. Dropping the slot withdraws all its items.
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use router_clock::{ClockInstant, RuntimeClock};
use tokio::sync::Notify;

const OWED_RETRY_DISTANCES: [Duration; 5] = [
    Duration::from_secs(5),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
];
const FAST_RETRIES: usize = 2;

#[derive(Default, Clone)]
pub(crate) struct OwedWork(Arc<Mutex<Vec<Arc<dyn HealthListener>>>>);

trait HealthListener: Send + Sync {
    #[cfg(any(test, feature = "call-lane-test-support"))]
    fn health_deadline(&self) -> Option<ClockInstant>;

    fn signal(&self, healthy_at: Option<ClockInstant>);
}

fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl OwedWork {
    pub(crate) fn slot<K: Ord + Send + 'static>(&self) -> OwedWorkSlot<K> {
        OwedWorkSlot {
            registry: self.clone(),
            entries: Arc::new(Entries {
                items: Mutex::default(),
                changed: Notify::new(),
            }),
        }
    }

    #[cfg(any(test, feature = "call-lane-test-support"))]
    pub(crate) fn active_count(&self) -> usize {
        lock(&self.0).len()
    }

    #[cfg(any(test, feature = "call-lane-test-support"))]
    pub(crate) fn health_deadline(&self) -> Option<ClockInstant> {
        lock(&self.0)
            .iter()
            .filter_map(|listener| listener.health_deadline())
            .min()
    }

    pub(crate) fn healthy(&self, now: ClockInstant) {
        for listener in lock(&self.0).iter() {
            listener.signal(Some(now));
        }
    }

    pub(crate) fn reconnected(&self) {
        for listener in lock(&self.0).iter() {
            listener.signal(None);
        }
    }
}

enum Eligibility {
    Fast(ClockInstant),
    Waiting(ClockInstant),
    Ready,
    InFlight,
}

struct Retry {
    next_step: usize,
    eligibility: Eligibility,
}

struct Entries<K> {
    items: Mutex<BTreeMap<K, Retry>>,
    changed: Notify,
}

impl<K: Send> HealthListener for Entries<K> {
    #[cfg(any(test, feature = "call-lane-test-support"))]
    fn health_deadline(&self) -> Option<ClockInstant> {
        lock(&self.items)
            .values()
            .filter_map(|retry| match retry.eligibility {
                Eligibility::Waiting(at) => Some(at),
                Eligibility::Ready | Eligibility::InFlight | Eligibility::Fast(_) => None,
            })
            .min()
    }

    fn signal(&self, healthy_at: Option<ClockInstant>) {
        let mut wake = false;
        for retry in lock(&self.items).values_mut() {
            if let Some(now) = healthy_at {
                if !matches!(retry.eligibility, Eligibility::Waiting(at) if now >= at) {
                    continue;
                }
            } else {
                retry.next_step = 0;
            }
            retry.eligibility = Eligibility::Ready;
            wake = true;
        }
        if wake {
            self.changed.notify_one();
        }
    }
}

pub struct OwedWorkSlot<K: Ord + Send + 'static> {
    registry: OwedWork,
    entries: Arc<Entries<K>>,
}

impl<K: Ord + Send + 'static> OwedWorkSlot<K> {
    // Registry before entries. Empty slots cost nothing on the heartbeat path.
    fn update(&self, change: impl FnOnce(&mut BTreeMap<K, Retry>)) {
        let mut active = lock(&self.registry.0);
        let mut items = lock(&self.entries.items);
        let empty = items.is_empty();
        change(&mut items);
        if empty && !items.is_empty() {
            active.push(self.entries.clone());
        } else if !empty && items.is_empty() {
            let listener: Arc<dyn HealthListener> = self.entries.clone();
            active.retain(|other| !Arc::ptr_eq(other, &listener));
        }
    }

    pub fn mark_owed(&self, key: K, now: ClockInstant) {
        self.mark(key, now, 0, false);
    }

    /// The event already paid the first two distances on its bounded timers.
    pub fn after_fast_retries(&self, key: K, now: ClockInstant) {
        self.mark(key, now, FAST_RETRIES, false);
    }

    pub fn retry_after_event(&self, key: K, now: ClockInstant) {
        self.mark(key, now, 0, true);
    }

    fn mark(&self, key: K, now: ClockInstant, first_step: usize, fast: bool) {
        self.update(|items| {
            let retry = items.entry(key).or_insert(Retry {
                next_step: first_step,
                eligibility: Eligibility::InFlight,
            });
            let step = retry.next_step.max(first_step);
            let due = now.after(
                OWED_RETRY_DISTANCES
                    .get(step)
                    .copied()
                    .unwrap_or(OWED_RETRY_DISTANCES[4]),
            );
            retry.eligibility = if fast && step < FAST_RETRIES {
                Eligibility::Fast(due)
            } else {
                Eligibility::Waiting(due)
            };
            retry.next_step = (step + 1).min(OWED_RETRY_DISTANCES.len() - 1);
        });
    }

    pub fn clear_owed(&self, key: &K) {
        self.update(|items| {
            items.remove(key);
        });
    }

    pub fn retain(&self, keep: impl Fn(&K) -> bool) {
        self.update(|items| items.retain(|key, _| keep(key)));
    }

    pub fn clear_all(&self) {
        self.update(BTreeMap::clear);
    }

    #[must_use]
    pub fn is_waiting(&self, key: &K) -> bool {
        lock(&self.entries.items)
            .get(key)
            .is_some_and(|item| !matches!(item.eligibility, Eligibility::InFlight))
    }

    pub async fn wait_if_present(slot: Option<&Self>) -> Vec<K>
    where
        K: Clone,
    {
        match slot {
            Some(slot) => slot.wait_due().await,
            None => std::future::pending().await,
        }
    }

    pub async fn wait_due(&self) -> Vec<K>
    where
        K: Clone,
    {
        loop {
            self.entries.changed.notified().await;
            let mut due = Vec::new();
            for (key, retry) in lock(&self.entries.items).iter_mut() {
                if matches!(retry.eligibility, Eligibility::Ready) {
                    retry.eligibility = Eligibility::InFlight;
                    due.push(key.clone());
                }
            }
            if !due.is_empty() {
                return due;
            }
        }
    }
}

impl<K: Ord + Send + 'static> Drop for OwedWorkSlot<K> {
    fn drop(&mut self) {
        self.clear_all();
    }
}

impl<K: Ord + Clone + Send + 'static> OwedWorkSlot<K> {
    /// Only the two finite retries use a deadline. All later waits need new link health.
    pub async fn wait_due_or_fast(&self, clock: &dyn RuntimeClock) -> Vec<K> {
        let next = lock(&self.entries.items)
            .values()
            .filter_map(|retry| {
                if let Eligibility::Fast(at) = retry.eligibility {
                    Some(at)
                } else {
                    None
                }
            })
            .min();
        let Some(at) = next else {
            return self.wait_due().await;
        };
        tokio::select! {
            due = self.wait_due() => due,
            () = clock.sleep_until(at) => {
                let now = clock.monotonic_now();
                let mut due = Vec::new();
                for (key,retry) in lock(&self.entries.items).iter_mut() {
                    if matches!(retry.eligibility, Eligibility::Fast(at) if now >= at) {
                        retry.eligibility = Eligibility::InFlight;
                        due.push(key.clone());
                    }
                }
                due
            }
        }
    }
}

#[cfg(test)]
mod owed_work_test;
