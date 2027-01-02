//! Order a thread's status reads with its resume verification. Otherwise a
//! concurrent delivery could see idle before the first readback was checked.
use collaboration_protocol::{CodexGeneration, UuidIdentity};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};
use tokio::sync::Mutex as AsyncMutex;

#[derive(Default, Eq, PartialEq)]
pub(super) enum ResumeState {
    #[default]
    Clear,
    Mismatched,
}

type ThreadKey = (UuidIdentity, u64, String);

#[derive(Default)]
pub(crate) struct ResumeQuarantine {
    threads: Mutex<HashMap<ThreadKey, Arc<AsyncMutex<ResumeState>>>>,
}

impl ResumeQuarantine {
    pub(super) fn for_thread(
        &self,
        generation: &CodexGeneration,
        thread_id: &str,
    ) -> Arc<AsyncMutex<ResumeState>> {
        let number = u64::from(generation.generation);
        let key = (
            generation.service_epoch.clone(),
            number,
            thread_id.to_owned(),
        );
        let mut threads = self.threads.lock().unwrap_or_else(PoisonError::into_inner);
        // Keep in-flight inspections (including waiters) and mismatches.
        // The gate advances monotonically within its service epoch.
        threads.retain(|(_, previous, _), state| {
            Arc::get_mut(state).is_none_or(|idle| {
                *previous >= number && *idle.get_mut() == ResumeState::Mismatched
            })
        });
        threads.entry(key).or_default().clone()
    }
}
