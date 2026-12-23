use crate::{
    custody_backend::{
        CustodyAccountKey, CustodyDurability, SWITCHBOARD_KEYCHAIN_SERVICE, SecretCustodyBackend,
        WriteOutcome,
    },
    error::{CustodyError, KeychainAccessError},
};
use zeroize::Zeroizing;

pub trait KeychainAccess: Send + Sync {
    fn read_secret(
        &self,
        service: &str,
        account: &str,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, KeychainAccessError>;
    /// Add only. Concurrent provisioning must never replace the winning key.
    fn add_secret(
        &self,
        service: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<(), KeychainAccessError>;
    fn delete_secret(&self, service: &str, account: &str) -> Result<bool, KeychainAccessError>;
    /// Rotate without ever deleting the old item first.
    fn put_secret(
        &self,
        service: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<(), KeychainAccessError>;
}

pub struct KeychainSecretCustodyBackend<K: KeychainAccess> {
    access: K,
}
impl<K: KeychainAccess> KeychainSecretCustodyBackend<K> {
    pub fn new(access: K) -> Self {
        Self { access }
    }
}

impl<K: KeychainAccess> SecretCustodyBackend for KeychainSecretCustodyBackend<K> {
    fn read_secret(
        &self,
        account: &CustodyAccountKey,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, CustodyError> {
        Ok(self
            .access
            .read_secret(SWITCHBOARD_KEYCHAIN_SERVICE, account.as_str())?)
    }
    fn write_secret_if_absent(
        &self,
        account: &CustodyAccountKey,
        secret: &[u8],
    ) -> Result<WriteOutcome, CustodyError> {
        match self
            .access
            .add_secret(SWITCHBOARD_KEYCHAIN_SERVICE, account.as_str(), secret)
        {
            Ok(()) => Ok(WriteOutcome::Created),
            Err(KeychainAccessError::AlreadyExists) => Ok(WriteOutcome::AlreadyPresent),
            Err(error) => Err(error.into()),
        }
    }
    fn put_secret(&self, account: &CustodyAccountKey, secret: &[u8]) -> Result<(), CustodyError> {
        Ok(self
            .access
            .put_secret(SWITCHBOARD_KEYCHAIN_SERVICE, account.as_str(), secret)?)
    }
    fn delete_secret(&self, account: &CustodyAccountKey) -> Result<bool, CustodyError> {
        Ok(self
            .access
            .delete_secret(SWITCHBOARD_KEYCHAIN_SERVICE, account.as_str())?)
    }
    fn durability(&self) -> CustodyDurability {
        CustodyDurability::MacOsKeychain
    }
}

#[cfg(any(test, feature = "test-support", not(feature = "keychain-test-guard")))]
pub(crate) fn validate_item(
    service: &str,
    account: &str,
) -> Result<CustodyAccountKey, KeychainAccessError> {
    if service != SWITCHBOARD_KEYCHAIN_SERVICE {
        return Err(KeychainAccessError::ServiceRejected);
    }
    CustodyAccountKey::parse(account).map_err(|_| KeychainAccessError::Unavailable)
}

pub fn with_platform_keychain_for_production<T>(
    operation: impl FnOnce(&dyn SecretCustodyBackend) -> Result<T, CustodyError>,
) -> Result<T, CustodyError> {
    #[cfg(any(test, feature = "keychain-test-guard"))]
    {
        let _ = operation;
        Err(CustodyError::TestKeychainAccessForbidden)
    }
    #[cfg(not(any(test, feature = "keychain-test-guard")))]
    operation(&KeychainSecretCustodyBackend::new(PlatformKeychainAccess))
}

#[cfg(not(any(test, feature = "keychain-test-guard")))]
pub(crate) struct PlatformKeychainAccess;

pub fn production_platform_keychain_backend()
-> Result<std::sync::Arc<dyn SecretCustodyBackend>, CustodyError> {
    #[cfg(any(test, feature = "keychain-test-guard"))]
    {
        Err(CustodyError::TestKeychainAccessForbidden)
    }
    #[cfg(all(
        not(target_os = "macos"),
        not(any(test, feature = "keychain-test-guard"))
    ))]
    {
        Err(KeychainAccessError::Unavailable.into())
    }
    #[cfg(all(target_os = "macos", not(any(test, feature = "keychain-test-guard"))))]
    {
        Ok(std::sync::Arc::new(KeychainSecretCustodyBackend::new(
            PlatformKeychainAccess,
        )))
    }
}

#[cfg(target_os = "macos")]
pub fn open_harness_keychain(
    root: &std::path::Path,
    now_ms: i64,
) -> Result<
    (
        std::sync::Arc<dyn SecretCustodyBackend>,
        crate::CustodyStoreId,
    ),
    CustodyError,
> {
    #[cfg(any(test, feature = "keychain-test-guard"))]
    {
        let _ = (root, now_ms);
        Err(CustodyError::TestKeychainAccessForbidden)
    }
    #[cfg(not(any(test, feature = "keychain-test-guard")))]
    {
        use crate::{CustodyStoreId, DataKeyCreation, private_directory::PrivateDirectory};
        let directory = PrivateDirectory::open(root, now_ms, DataKeyCreation::MayCreate)?;
        let _lock = directory.lock(DataKeyCreation::MayCreate)?;
        let id = match directory.read("store-id")? {
            Some(bytes) => CustodyStoreId::parse_canonical(
                std::str::from_utf8(&bytes).map_err(|_| CustodyError::InvalidStoreId)?,
            )?,
            None => {
                let id = CustodyStoreId::generate(now_ms)?;
                if directory.publish("store-id", id.to_string().as_bytes(), false)?
                    != WriteOutcome::Created
                {
                    return Err(CustodyError::StorageFailure);
                }
                id
            }
        };
        Ok((production_platform_keychain_backend()?, id))
    }
}

#[cfg(all(
    not(target_os = "macos"),
    not(any(test, feature = "keychain-test-guard"))
))]
impl KeychainAccess for PlatformKeychainAccess {
    fn read_secret(
        &self,
        service: &str,
        account: &str,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, KeychainAccessError> {
        validate_item(service, account)?;
        Err(KeychainAccessError::Unavailable)
    }
    fn add_secret(
        &self,
        service: &str,
        account: &str,
        _secret: &[u8],
    ) -> Result<(), KeychainAccessError> {
        validate_item(service, account)?;
        Err(KeychainAccessError::Unavailable)
    }
    fn put_secret(
        &self,
        service: &str,
        account: &str,
        _secret: &[u8],
    ) -> Result<(), KeychainAccessError> {
        validate_item(service, account)?;
        Err(KeychainAccessError::Unavailable)
    }
    fn delete_secret(&self, service: &str, account: &str) -> Result<bool, KeychainAccessError> {
        validate_item(service, account)?;
        Err(KeychainAccessError::Unavailable)
    }
}

#[cfg(all(target_os = "macos", any(test, not(feature = "keychain-test-guard"))))]
#[path = "macos_keychain.rs"]
mod macos_keychain;

#[cfg(test)]
#[path = "keychain_backend_test.rs"]
mod tests;
