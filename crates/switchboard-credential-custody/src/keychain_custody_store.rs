//! The production Keychain custody store: Switchboard Keychain items, scoped by a
//! store id kept in a private `0600` marker under the Router's state root.
use crate::{
    custody_backend::{CustodyStoreId, SecretCustodyBackend},
    error::CustodyError,
};
use std::{path::Path, sync::Arc};

/// The same marker name the sealed-file store uses, so one root never holds two ids.
#[cfg(not(any(test, feature = "keychain-test-guard")))]
const STORE_ID: &str = "store-id";

/// Open the platform Keychain as an owned custody backend with its store id.
/// Every test build, and every build that enables `keychain-test-guard`, refuses
/// before touching the disk or the Keychain.
pub fn open_platform_keychain_custody_for_production(
    root: impl AsRef<Path>,
    now_ms: i64,
) -> Result<(Arc<dyn SecretCustodyBackend>, CustodyStoreId), CustodyError> {
    #[cfg(any(test, feature = "keychain-test-guard"))]
    {
        let _ = (root, now_ms);
        Err(CustodyError::TestKeychainAccessForbidden)
    }
    #[cfg(not(any(test, feature = "keychain-test-guard")))]
    {
        let store_id = load_or_create_store_id(root.as_ref(), now_ms)?;
        let backend: Arc<dyn SecretCustodyBackend> =
            Arc::new(crate::keychain_backend::KeychainSecretCustodyBackend::new(
                crate::keychain_backend::PlatformKeychainAccess,
            ));
        Ok((backend, store_id))
    }
}

#[cfg(not(any(test, feature = "keychain-test-guard")))]
fn load_or_create_store_id(root: &Path, now_ms: i64) -> Result<CustodyStoreId, CustodyError> {
    use crate::{
        custody_backend::WriteOutcome, data_key::DataKeyCreation,
        private_directory::PrivateDirectory,
    };
    let parse = |bytes: &[u8]| {
        CustodyStoreId::parse_canonical(
            std::str::from_utf8(bytes).map_err(|_| CustodyError::InvalidStoreId)?,
        )
    };
    let directory = PrivateDirectory::open(root, now_ms, DataKeyCreation::MayCreate)?;
    let _lock = directory.lock(DataKeyCreation::MayCreate)?;
    if let Some(bytes) = directory.read(STORE_ID)? {
        return parse(&bytes);
    }
    let store_id = CustodyStoreId::generate(now_ms)?;
    match directory.publish(STORE_ID, store_id.to_string().as_bytes(), false)? {
        WriteOutcome::Created => Ok(store_id),
        WriteOutcome::AlreadyPresent => parse(
            &directory
                .read(STORE_ID)?
                .ok_or(CustodyError::StorageFailure)?,
        ),
    }
}

#[cfg(test)]
#[path = "keychain_custody_store_test.rs"]
mod tests;
