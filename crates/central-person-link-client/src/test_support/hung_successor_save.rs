//! A login item whose save of a new login hangs until the test decides how it ends.

use std::{
    fs::{File, TryLockError},
    path::Path,
    sync::{Arc, Mutex, mpsc},
};

use tokio::sync::Notify;
use zeroize::Zeroizing;

use super::fixture_authority::FixtureCredential;
use crate::{FleetCredentialError, FleetCredentialStore};

/// The fixture item, whose save of a new login blocks like a hung Keychain.
pub struct HungSuccessorSave {
    item: Arc<FixtureCredential>,
    pub started: Notify,
    released: Mutex<mpsc::Receiver<()>>,
}

impl HungSuccessorSave {
    /// Each message on the sender lets one save go through. Dropping the sender ends the
    /// save with nothing written, as the end of its process would.
    pub fn around(item: Arc<FixtureCredential>) -> (Arc<Self>, mpsc::Sender<()>) {
        let (release, released) = mpsc::channel();
        let store = Arc::new(Self {
            item,
            started: Notify::new(),
            released: Mutex::new(released),
        });
        (store, release)
    }

    /// Whether another process could take the refresh lock now.
    pub fn refresh_lock_is_free(&self) -> bool {
        let attempt = File::open(self.refresh_lock_path()).unwrap().try_lock();
        assert!(!matches!(attempt, Err(TryLockError::Error(_))));
        attempt.is_ok()
    }
}

impl FleetCredentialStore for HungSuccessorSave {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, FleetCredentialError> {
        self.item.load()
    }

    fn compare_and_save(
        &self,
        expected: Option<&[u8]>,
        replacement: &[u8],
    ) -> Result<(), FleetCredentialError> {
        let incoming: serde_json::Value =
            serde_json::from_slice(replacement).map_err(|_| FleetCredentialError::Save)?;
        if incoming.get("state").and_then(serde_json::Value::as_str) == Some("ready") {
            self.started.notify_one();
            self.released
                .lock()
                .map_err(|_| FleetCredentialError::Save)?
                .recv()
                .map_err(|_| FleetCredentialError::Save)?;
        }
        self.item.compare_and_save(expected, replacement)
    }

    fn refresh_lock_path(&self) -> &Path {
        self.item.refresh_lock_path()
    }
}
