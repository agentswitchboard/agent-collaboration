//! A new search replaces just this person's outstanding search in this session.
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};
type Key = (
    switchboard_session_log::SessionLogKey,
    workspace_ids::PersonId,
);
#[derive(Default)]
pub(crate) struct FileSearches(Mutex<BTreeMap<Key, Arc<AtomicBool>>>);
pub(crate) struct SearchLease<'a> {
    searches: &'a FileSearches,
    key: Key,
    pub(crate) cancelled: Arc<AtomicBool>,
}
impl FileSearches {
    pub(crate) fn start(&self, key: Key) -> SearchLease<'_> {
        let cancelled = Arc::new(AtomicBool::new(false));
        if let Some(old) = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.clone(), cancelled.clone())
        {
            old.store(true, Ordering::Release);
        }
        SearchLease {
            searches: self,
            key,
            cancelled,
        }
    }
}
impl Drop for SearchLease<'_> {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        let mut active = self
            .searches
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if active
            .get(&self.key)
            .is_some_and(|flag| Arc::ptr_eq(flag, &self.cancelled))
        {
            active.remove(&self.key);
        }
    }
}

#[cfg(test)]
#[path = "file_searches_test.rs"]
mod tests;
