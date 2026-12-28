//! Keep the real fixture CAS while observing which baseline each attempt used.
use central_person_link_client::{
    FleetCredentialError, FleetCredentialStore, test_support::fixture_authority::FixtureCredential,
};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};
use zeroize::Zeroizing;

pub(super) struct SaveAttempts {
    item: Arc<FixtureCredential>,
    attempts: Mutex<Vec<Option<Zeroizing<Vec<u8>>>>>,
}

impl SaveAttempts {
    pub(super) fn observe(item: Arc<FixtureCredential>) -> Arc<Self> {
        Arc::new(Self {
            item,
            attempts: Mutex::default(),
        })
    }

    pub(super) fn assert_attempts(&self, count: usize, initial: Option<&[u8]>) {
        let attempts = self.attempts.lock().unwrap();
        assert_eq!(attempts.len(), count);
        assert!(
            attempts
                .iter()
                .all(|value| value.as_ref().map(|bytes| bytes.as_slice()) == initial)
        );
    }
}

impl FleetCredentialStore for SaveAttempts {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, FleetCredentialError> {
        self.item.load()
    }

    fn compare_and_save(
        &self,
        expected: Option<&[u8]>,
        replacement: &[u8],
    ) -> Result<(), FleetCredentialError> {
        self.attempts
            .lock()
            .map_err(|_| FleetCredentialError::Save)?
            .push(expected.map(|bytes| Zeroizing::new(bytes.to_vec())));
        self.item.compare_and_save(expected, replacement)
    }

    fn refresh_lock_path(&self) -> &Path {
        self.item.refresh_lock_path()
    }
}
