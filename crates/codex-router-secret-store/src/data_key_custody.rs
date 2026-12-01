//! Custody of the Router's one data key: where it lives, how it is loaded, and
//! whether a load may provision it. The macOS Keychain is today's custody.

use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use uuid::Uuid;
use zeroize::Zeroizing;

use crate::file_backend::FileSecretStore;
use crate::model::SecretStoreError;

/// Whether a load may provision a new key. A store holding any sealed data
/// loads with `MustExist`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DataKeyCreation {
    MayCreate,
    MustExist,
}

/// Whether the key outlives this process.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyDurability {
    Persistent,
    MemoryOnly,
}

/// Where the Router's one data key lives: the macOS Keychain today; a mounted
/// file, a KMS unwrap or process memory later. An implementation owns any
/// blocking it does and runs it off the async runtime.
pub trait DataKeyCustody: Send + Sync + 'static {
    /// Loads the key, provisioning it only when `creation` allows.
    fn load(
        &self,
        creation: DataKeyCreation,
    ) -> impl Future<Output = Result<PooledCredentialDataKey, SecretStoreError>> + Send;

    /// Whether keys survive this process.
    fn durability(&self) -> KeyDurability;
}

/// The data key held in the user's Keychain under the secret root's store id.
#[derive(Clone)]
pub struct KeychainDataKeyCustody {
    secret_root: PathBuf,
    keychain: KeychainSource,
}

#[derive(Clone)]
enum KeychainSource {
    /// The system Keychain; test builds refuse it before constructing it.
    Platform,
    Injected(Arc<dyn KeychainAccess>),
}

impl KeychainDataKeyCustody {
    /// The production custody over the system Keychain.
    #[must_use]
    pub fn production(secret_root: PathBuf) -> Self {
        Self {
            secret_root,
            keychain: KeychainSource::Platform,
        }
    }

    /// The same custody over an injected Keychain boundary.
    #[must_use]
    pub fn with_keychain(secret_root: PathBuf, keychain: Arc<dyn KeychainAccess>) -> Self {
        Self {
            secret_root,
            keychain: KeychainSource::Injected(keychain),
        }
    }
}

impl DataKeyCustody for KeychainDataKeyCustody {
    async fn load(
        &self,
        creation: DataKeyCreation,
    ) -> Result<PooledCredentialDataKey, SecretStoreError> {
        let root = self.secret_root.clone();
        let keychain = self.keychain.clone();
        tokio::task::spawn_blocking(move || match keychain {
            KeychainSource::Platform => with_platform_keychain_for_production(|platform| {
                load_data_key_blocking(&root, creation, platform)
            }),
            KeychainSource::Injected(keychain) => {
                load_data_key_blocking(&root, creation, keychain.as_ref())
            }
        })
        .await
        .map_err(|_| SecretStoreError::KeyUnavailable)?
    }

    fn durability(&self) -> KeyDurability {
        KeyDurability::Persistent
    }
}

/// One blocking load from the Keychain. `MustExist` opens the root read-only,
/// publishes no store id and never adds a Keychain item.
pub(crate) fn load_data_key_blocking(
    secret_root: &Path,
    creation: DataKeyCreation,
    keychain: &dyn KeychainAccess,
) -> Result<PooledCredentialDataKey, SecretStoreError> {
    let must_exist = creation == DataKeyCreation::MustExist;
    let file_store = if must_exist {
        FileSecretStore::open_read_only(secret_root).map_err(|error| match error {
            SecretStoreError::Filesystem { source, .. }
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                SecretStoreError::KeyMissing
            }
            other => other,
        })?
    } else {
        FileSecretStore::open(secret_root)?
    };
    load_or_provision_data_key(&file_store, keychain, must_exist)
}

/// The only Keychain service accepted by Router's production adapter.
pub const ROUTER_KEYCHAIN_SERVICE: &str = "codex-router";

const POOLED_KEY_ACCOUNT_PREFIX: &str = "pooled-credential-key:";
const AES_256_KEY_LENGTH: usize = 32;

/// AES-256 data key shared by credential-store handles in one process.
#[derive(Clone)]
pub struct PooledCredentialDataKey(Arc<Zeroizing<[u8; AES_256_KEY_LENGTH]>>);

impl PooledCredentialDataKey {
    /// Wraps one exact AES-256 key, clearing it when the final handle drops.
    #[must_use]
    pub fn from_bytes(bytes: [u8; AES_256_KEY_LENGTH]) -> Self {
        Self(Arc::new(Zeroizing::new(bytes)))
    }

    /// Generates a data key from the operating system's cryptographic random source.
    pub fn generate() -> Result<Self, SecretStoreError> {
        let mut bytes = Zeroizing::new([0_u8; AES_256_KEY_LENGTH]);
        getrandom::fill(&mut *bytes).map_err(SecretStoreError::RandomnessUnavailable)?;
        Ok(Self::from_bytes(*bytes))
    }

    pub(crate) fn bytes(&self) -> &[u8; AES_256_KEY_LENGTH] {
        &self.0
    }
}

impl fmt::Debug for PooledCredentialDataKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("PooledCredentialDataKey")
            .field(&"[REDACTED]")
            .finish()
    }
}

/// Narrow seam for loading and creating Router's one pooled-credential Keychain item.
pub trait KeychainAccess: Send + Sync {
    /// Reads the requested item, returning `None` only when the item is absent.
    fn read_secret(
        &self,
        service: &str,
        account: &str,
    ) -> Result<Option<Vec<u8>>, KeychainAccessError>;

    /// Adds an item only when the service/account pair is absent.
    fn add_secret(
        &self,
        service: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<(), KeychainAccessError>;
}

/// Keychain boundary failures, kept independent of platform error text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeychainAccessError {
    /// The caller requested a Keychain service other than Router's own service.
    ServiceRejected,
    /// The Keychain is locked, denied, unavailable, or returned an unclassified error.
    Unavailable,
    /// A test build attempted to use the production Keychain adapter.
    TestKeychainAccessForbidden,
}

/// System Keychain implementation; non-macOS targets fail closed.
#[cfg(not(any(test, feature = "keychain-test-guard")))]
struct PlatformKeychainAccess;

#[cfg(all(target_os = "macos", not(any(test, feature = "keychain-test-guard"))))]
impl KeychainAccess for PlatformKeychainAccess {
    fn read_secret(
        &self,
        service: &str,
        account: &str,
    ) -> Result<Option<Vec<u8>>, KeychainAccessError> {
        ensure_router_keychain_service(service)?;
        use apple_native_keyring_store::keychain::{Cred, MacKeychainDomain};

        let entry = Cred::build(MacKeychainDomain::User, service, account).map_err(|error| {
            record_keychain_read_failure("entry_build", &error);
            KeychainAccessError::Unavailable
        })?;
        match entry.get_secret() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(error) => {
                record_keychain_read_failure("get_secret", &error);
                Err(KeychainAccessError::Unavailable)
            }
        }
    }

    fn add_secret(
        &self,
        service: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<(), KeychainAccessError> {
        ensure_router_keychain_service(service)?;
        use security_framework::os::macos::keychain::{SecKeychain, SecPreferencesDomain};

        let keychain = SecKeychain::default_for_domain(SecPreferencesDomain::User)
            .map_err(|_| KeychainAccessError::Unavailable)?;
        keychain
            .add_generic_password(service, account, secret)
            .map_err(|_| KeychainAccessError::Unavailable)
    }
}

#[cfg(all(target_os = "macos", not(any(test, feature = "keychain-test-guard"))))]
fn record_keychain_read_failure(stage: &'static str, error: &keyring_core::Error) {
    let (failure_class, os_status) = keychain_failure_metadata(error);
    tracing::warn!(
        keychain_stage = stage,
        keychain_failure_class = failure_class,
        keychain_os_status = os_status,
        "Router Keychain read failed"
    );
}

#[cfg(all(target_os = "macos", any(test, not(feature = "keychain-test-guard"))))]
fn keychain_failure_metadata(error: &keyring_core::Error) -> (&'static str, Option<i32>) {
    use keyring_core::Error;
    let failure_class = match error {
        Error::PlatformFailure(_) => "platform_failure",
        Error::NoStorageAccess(_) => "no_storage_access",
        Error::NoEntry => "no_entry",
        Error::BadEncoding(_) => "bad_encoding",
        Error::BadDataFormat(_, _) => "bad_data_format",
        Error::BadStoreFormat(_) => "bad_store_format",
        Error::TooLong(_, _) => "attribute_too_long",
        Error::Invalid(_, _) => "invalid_attribute",
        Error::Ambiguous(_) => "ambiguous_entry",
        Error::NoDefaultStore => "no_default_store",
        Error::NotSupportedByStore(_) => "unsupported_operation",
        _ => "unclassified",
    };
    // Borrow only the concrete error's numeric status. Display/Debug can call
    // platform APIs and can retain arbitrary backend or credential payloads.
    let os_status = match error {
        Error::PlatformFailure(platform) | Error::NoStorageAccess(platform) => platform
            .as_ref()
            .downcast_ref::<security_framework::base::Error>()
            .map(|error| error.code()),
        _ => None,
    };
    (failure_class, os_status)
}

#[cfg(all(
    not(target_os = "macos"),
    not(any(test, feature = "keychain-test-guard"))
))]
impl KeychainAccess for PlatformKeychainAccess {
    fn read_secret(
        &self,
        service: &str,
        _account: &str,
    ) -> Result<Option<Vec<u8>>, KeychainAccessError> {
        ensure_router_keychain_service(service)?;
        Err(KeychainAccessError::Unavailable)
    }

    fn add_secret(
        &self,
        service: &str,
        _account: &str,
        _secret: &[u8],
    ) -> Result<(), KeychainAccessError> {
        ensure_router_keychain_service(service)?;
        Err(KeychainAccessError::Unavailable)
    }
}

/// Runs one operation through the system Keychain adapter in production.
///
/// Test builds fail closed before constructing the adapter. Tests must inject
/// an explicit `KeychainAccess` implementation instead.
pub(crate) fn with_platform_keychain_for_production<TResult>(
    operation: impl FnOnce(&dyn KeychainAccess) -> Result<TResult, SecretStoreError>,
) -> Result<TResult, SecretStoreError> {
    #[cfg(any(test, feature = "keychain-test-guard"))]
    {
        let _ = operation;
        Err(SecretStoreError::TestKeychainAccessForbidden)
    }
    #[cfg(not(any(test, feature = "keychain-test-guard")))]
    {
        operation(&PlatformKeychainAccess)
    }
}

pub(crate) fn load_or_create_pooled_credential_data_key(
    file_store: &FileSecretStore,
    keychain: &dyn KeychainAccess,
) -> Result<PooledCredentialDataKey, SecretStoreError> {
    let store_id = read_or_publish_store_id(file_store, false)?;
    let keychain_account = format!("{POOLED_KEY_ACCOUNT_PREFIX}{store_id}");
    let stored_key = read_keychain_secret(keychain, &keychain_account)?;
    if let Some(secret) = stored_key {
        return data_key_from_secret(secret);
    }
    if file_store.has_any_v2_files()? {
        return read_required_data_key(keychain, &keychain_account);
    }

    let generated_key = PooledCredentialDataKey::generate()?;
    match add_keychain_secret(keychain, &keychain_account, generated_key.bytes()) {
        Ok(()) => Ok(generated_key),
        Err(SecretStoreError::KeyUnavailable) => {
            // Another first opener may have published the item between the read and add.
            match read_keychain_secret(keychain, &keychain_account)? {
                Some(secret) => data_key_from_secret(secret),
                None => Err(SecretStoreError::KeyUnavailable),
            }
        }
        Err(error) => Err(error),
    }
}

/// Provisions the shared item only when the caller holds no sealed data
/// (`must_exist` false) and no encrypted credential files exist either.
pub(crate) fn load_or_provision_data_key(
    file_store: &FileSecretStore,
    keychain: &dyn KeychainAccess,
    must_exist: bool,
) -> Result<PooledCredentialDataKey, SecretStoreError> {
    let store_id = read_or_publish_store_id(file_store, must_exist)?;
    let account = format!("{POOLED_KEY_ACCOUNT_PREFIX}{store_id}");
    if let Some(secret) = read_keychain_secret(keychain, &account)? {
        return data_key_from_secret(secret);
    }
    if must_exist || file_store.has_any_v2_files()? {
        return read_required_data_key(keychain, &account);
    }

    let generated_key = PooledCredentialDataKey::generate()?;
    match add_keychain_secret(keychain, &account, generated_key.bytes()) {
        Ok(()) => Ok(generated_key),
        Err(SecretStoreError::KeyUnavailable) => match read_keychain_secret(keychain, &account)? {
            Some(secret) => data_key_from_secret(secret),
            None => Err(SecretStoreError::KeyUnavailable),
        },
        Err(error) => Err(error),
    }
}

fn read_or_publish_store_id(
    file_store: &FileSecretStore,
    sealed_bytes_present: bool,
) -> Result<PooledCredentialStoreId, SecretStoreError> {
    let marker = match file_store.read_store_id_file()? {
        Some(marker) => marker,
        None => {
            if !sealed_bytes_present && !file_store.has_any_v2_files()? {
                let candidate = PooledCredentialStoreId::new();
                file_store.publish_store_id_if_absent(&candidate.to_string())?;
            }
            // A peer may have published the ID before the sealed data appeared.
            file_store
                .read_store_id_file()?
                .ok_or(SecretStoreError::KeyMissing)?
        }
    };
    PooledCredentialStoreId::parse(&marker, file_store)
}

fn read_required_data_key(
    keychain: &dyn KeychainAccess,
    account: &str,
) -> Result<PooledCredentialDataKey, SecretStoreError> {
    // An opener may have added the key between our first read and the envelope check.
    let secret = read_keychain_secret(keychain, account)?.ok_or(SecretStoreError::KeyMissing)?;
    data_key_from_secret(secret)
}

fn read_keychain_secret(
    keychain: &dyn KeychainAccess,
    account: &str,
) -> Result<Option<Zeroizing<Vec<u8>>>, SecretStoreError> {
    match keychain.read_secret(ROUTER_KEYCHAIN_SERVICE, account) {
        Ok(secret) => Ok(secret.map(Zeroizing::new)),
        Err(KeychainAccessError::ServiceRejected) => Err(SecretStoreError::KeychainServiceRejected),
        Err(KeychainAccessError::Unavailable) => Err(SecretStoreError::KeyUnavailable),
        Err(KeychainAccessError::TestKeychainAccessForbidden) => {
            Err(SecretStoreError::TestKeychainAccessForbidden)
        }
    }
}

fn add_keychain_secret(
    keychain: &dyn KeychainAccess,
    account: &str,
    secret: &[u8],
) -> Result<(), SecretStoreError> {
    match keychain.add_secret(ROUTER_KEYCHAIN_SERVICE, account, secret) {
        Ok(()) => Ok(()),
        Err(KeychainAccessError::ServiceRejected) => Err(SecretStoreError::KeychainServiceRejected),
        Err(KeychainAccessError::Unavailable) => Err(SecretStoreError::KeyUnavailable),
        Err(KeychainAccessError::TestKeychainAccessForbidden) => {
            Err(SecretStoreError::TestKeychainAccessForbidden)
        }
    }
}

fn data_key_from_secret(
    secret: Zeroizing<Vec<u8>>,
) -> Result<PooledCredentialDataKey, SecretStoreError> {
    if secret.len() != AES_256_KEY_LENGTH {
        return Err(SecretStoreError::InvalidDataKey);
    }
    let mut key_bytes = Zeroizing::new([0_u8; AES_256_KEY_LENGTH]);
    key_bytes.copy_from_slice(&secret);
    Ok(PooledCredentialDataKey::from_bytes(*key_bytes))
}

#[cfg(any(test, not(feature = "keychain-test-guard")))]
fn ensure_router_keychain_service(service: &str) -> Result<(), KeychainAccessError> {
    if service == ROUTER_KEYCHAIN_SERVICE {
        Ok(())
    } else {
        Err(KeychainAccessError::ServiceRejected)
    }
}

struct PooledCredentialStoreId(Uuid);

impl PooledCredentialStoreId {
    fn new() -> Self {
        Self(Uuid::now_v7())
    }

    fn parse(value: &str, file_store: &FileSecretStore) -> Result<Self, SecretStoreError> {
        Uuid::parse_str(value.trim()).map(Self).map_err(|_| {
            SecretStoreError::InvalidCredentialStoreMarker {
                path: file_store.root().join("store-id"),
            }
        })
    }
}

impl fmt::Display for PooledCredentialStoreId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

#[cfg(all(test, target_os = "macos"))]
#[path = "data_key_custody/temporary_keychain_tests.rs"]
pub(crate) mod temporary_keychain_tests;

#[cfg(test)]
#[path = "data_key_custody_test.rs"]
mod tests;
