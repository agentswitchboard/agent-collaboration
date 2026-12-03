//! Controls one real MustExist Keychain read at a time in the Wake fixtures.

use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

use codex_router_secret_store::data_key_custody::{KeychainAccess, KeychainAccessError};
use tokio::sync::oneshot;

#[derive(Clone, Copy, Default)]
pub(super) enum KeyMode {
    #[default]
    Available,
    Missing,
    Wrong,
    Unavailable,
}

#[derive(Default)]
pub(super) struct SessionKeychain {
    mode: Mutex<KeyMode>,
    next_read: Mutex<Option<KeyReadGate>>,
    reads: AtomicUsize,
    additions: AtomicUsize,
}

struct KeyReadGate {
    entered: oneshot::Sender<()>,
    release: oneshot::Receiver<()>,
}

impl SessionKeychain {
    pub(super) fn set(&self, mode: KeyMode) {
        *self.mode.lock().unwrap() = mode;
    }

    pub(super) fn hold_next_read(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (entered, wait_for_entry) = oneshot::channel();
        let (release, wait_for_release) = oneshot::channel();
        assert!(
            self.next_read
                .lock()
                .unwrap()
                .replace(KeyReadGate {
                    entered,
                    release: wait_for_release,
                })
                .is_none()
        );
        (wait_for_entry, release)
    }

    pub(super) fn reads(&self) -> usize {
        self.reads.load(Ordering::Relaxed)
    }

    pub(super) fn additions(&self) -> usize {
        self.additions.load(Ordering::Relaxed)
    }
}

impl KeychainAccess for SessionKeychain {
    fn read_secret(&self, _: &str, _: &str) -> Result<Option<Vec<u8>>, KeychainAccessError> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        let mode = *self
            .mode
            .lock()
            .map_err(|_| KeychainAccessError::Unavailable)?;
        let hold = self
            .next_read
            .lock()
            .map_err(|_| KeychainAccessError::Unavailable)?
            .take();
        if let Some(hold) = hold {
            hold.entered
                .send(())
                .map_err(|_| KeychainAccessError::Unavailable)?;
            hold.release
                .blocking_recv()
                .map_err(|_| KeychainAccessError::Unavailable)?;
        }
        match mode {
            // The existing test-only enrollment store holds this same key.
            KeyMode::Available => Ok(Some(vec![0x71; 32])),
            KeyMode::Missing => Ok(None),
            KeyMode::Wrong => Ok(Some(vec![0x72; 32])),
            KeyMode::Unavailable => Err(KeychainAccessError::Unavailable),
        }
    }

    fn add_secret(&self, _: &str, _: &str, _: &[u8]) -> Result<(), KeychainAccessError> {
        self.additions.fetch_add(1, Ordering::Relaxed);
        Err(KeychainAccessError::Unavailable)
    }
}
