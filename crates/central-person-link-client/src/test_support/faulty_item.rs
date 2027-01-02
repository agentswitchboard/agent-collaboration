//! A login item whose Keychain calls fail or hang where a test says so.

use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex, mpsc},
};

use tokio::sync::Notify;
use zeroize::Zeroizing;

use super::fixture_authority::FixtureCredential;
use crate::{FleetCredentialError, FleetCredentialStore};

/// What happens instead of one Keychain call, or before it.
pub enum KeychainFault {
    None,
    Refuse(FleetCredentialError),
    /// Blocks until the sender sends, which lets the call through, or is dropped, which ends
    /// the call with nothing read or written.
    Hang(mpsc::Receiver<()>),
}

/// The fixture item behind scripted faults. A call with no fault left goes straight through.
pub struct FaultyItem {
    pub item: Arc<FixtureCredential>,
    /// One per load, in order. A refresh loads once without the lock, then once with it.
    pub loads: Mutex<VecDeque<KeychainFault>>,
    /// One per save, in order.
    pub saves: Mutex<VecDeque<KeychainFault>>,
    /// Told when a scripted hang begins.
    pub hanging: Notify,
}

impl FaultyItem {
    pub fn around(item: Arc<FixtureCredential>) -> Arc<Self> {
        Arc::new(Self {
            item,
            loads: Mutex::default(),
            saves: Mutex::default(),
            hanging: Notify::new(),
        })
    }

    fn meet_next_fault(
        &self,
        faults: &Mutex<VecDeque<KeychainFault>>,
        ended: FleetCredentialError,
    ) -> Result<(), FleetCredentialError> {
        let fault = faults.lock().map_err(|_| ended)?.pop_front();
        match fault {
            None | Some(KeychainFault::None) => Ok(()),
            Some(KeychainFault::Refuse(error)) => Err(error),
            Some(KeychainFault::Hang(released)) => {
                self.hanging.notify_one();
                released.recv().map_err(|_| ended)
            }
        }
    }
}

impl FleetCredentialStore for FaultyItem {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, FleetCredentialError> {
        self.meet_next_fault(&self.loads, FleetCredentialError::Read)?;
        self.item.load()
    }

    fn compare_and_save(
        &self,
        expected: Option<&[u8]>,
        replacement: &[u8],
    ) -> Result<(), FleetCredentialError> {
        self.meet_next_fault(&self.saves, FleetCredentialError::Save)?;
        self.item.compare_and_save(expected, replacement)
    }

    fn refresh_lock_path(&self) -> &Path {
        self.item.refresh_lock_path()
    }
}
