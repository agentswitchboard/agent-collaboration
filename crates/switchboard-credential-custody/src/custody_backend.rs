use crate::{error::CustodyError, sealed_envelope::random_bytes};
pub(crate) const MAX_SAFE_JS_INTEGER: i64 = 9_007_199_254_740_991;
use switchboard_account_contracts::AccountProfileId;
use uuid::{Uuid, Variant};
use zeroize::Zeroizing;

pub const SWITCHBOARD_KEYCHAIN_SERVICE: &str = "dev.shravansunder.switchboard";
pub const CORE_DATA_KEY_ACCOUNT_PREFIX: &str = "core-data-key:";
pub const HARNESS_TOKEN_ACCOUNT_PREFIX: &str = "harness-token:";
pub const MACHINE_HANDOFF_SIGN_KEY_ACCOUNT_PREFIX: &str = "machine-handoff-sign-key:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CustodyStoreId(Uuid);

pub(crate) fn canonical_uuid(value: &str) -> Option<Uuid> {
    let id = Uuid::try_parse(value).ok()?;
    (id.get_version_num() == 7
        && id.get_variant() == Variant::RFC4122
        && id.hyphenated().to_string() == value)
        .then_some(id)
}

impl CustodyStoreId {
    pub fn new_v7_from(unix_ms: u64, entropy: [u8; 10]) -> Self {
        Self(uuid::Builder::from_unix_timestamp_millis(unix_ms, &entropy).into_uuid())
    }

    pub fn generate(now_ms: i64) -> Result<Self, CustodyError> {
        if !(0..=MAX_SAFE_JS_INTEGER).contains(&now_ms) {
            return Err(CustodyError::InvalidTimestamp);
        }
        Ok(Self::new_v7_from(
            u64::try_from(now_ms).map_err(|_| CustodyError::InvalidTimestamp)?,
            *random_bytes::<10>()?,
        ))
    }
    pub fn parse_canonical(value: &str) -> Result<Self, CustodyError> {
        canonical_uuid(value)
            .map(Self)
            .ok_or(CustodyError::InvalidStoreId)
    }
    pub fn as_bytes(&self) -> &[u8; 16] {
        self.0.as_bytes()
    }
}

impl std::fmt::Display for CustodyStoreId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustodyAccountKey(String);

impl CustodyAccountKey {
    pub fn core_data_key(id: CustodyStoreId) -> Self {
        Self(format!("{CORE_DATA_KEY_ACCOUNT_PREFIX}{id}"))
    }
    pub fn machine_handoff_sign_key(id: CustodyStoreId) -> Self {
        Self(format!("{MACHINE_HANDOFF_SIGN_KEY_ACCOUNT_PREFIX}{id}"))
    }
    pub fn harness_token(id: AccountProfileId) -> Self {
        Self(format!("{HARNESS_TOKEN_ACCOUNT_PREFIX}{}", id.as_uuid()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn parse(value: &str) -> Result<Self, CustodyError> {
        [
            CORE_DATA_KEY_ACCOUNT_PREFIX,
            HARNESS_TOKEN_ACCOUNT_PREFIX,
            MACHINE_HANDOFF_SIGN_KEY_ACCOUNT_PREFIX,
        ]
        .into_iter()
        .find_map(|prefix| value.strip_prefix(prefix).and_then(canonical_uuid))
        .map(|_| Self(value.to_owned()))
        .ok_or(CustodyError::AccountKeyRejected)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOutcome {
    Created,
    AlreadyPresent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustodyDurability {
    MacOsKeychain,
    SealedLinuxDataVolume,
    MemoryOnly,
}

pub trait SecretCustodyBackend: Send + Sync {
    fn read_secret(
        &self,
        account: &CustodyAccountKey,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, CustodyError>;
    fn write_secret_if_absent(
        &self,
        account: &CustodyAccountKey,
        secret: &[u8],
    ) -> Result<WriteOutcome, CustodyError>;
    fn put_secret(&self, account: &CustodyAccountKey, secret: &[u8]) -> Result<(), CustodyError>;
    fn delete_secret(&self, account: &CustodyAccountKey) -> Result<bool, CustodyError>;
    fn durability(&self) -> CustodyDurability;
}

impl<B: SecretCustodyBackend + ?Sized> SecretCustodyBackend for &B {
    fn read_secret(
        &self,
        account: &CustodyAccountKey,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, CustodyError> {
        (**self).read_secret(account)
    }
    fn write_secret_if_absent(
        &self,
        account: &CustodyAccountKey,
        secret: &[u8],
    ) -> Result<WriteOutcome, CustodyError> {
        (**self).write_secret_if_absent(account, secret)
    }
    fn put_secret(&self, account: &CustodyAccountKey, secret: &[u8]) -> Result<(), CustodyError> {
        (**self).put_secret(account, secret)
    }
    fn delete_secret(&self, account: &CustodyAccountKey) -> Result<bool, CustodyError> {
        (**self).delete_secret(account)
    }
    fn durability(&self) -> CustodyDurability {
        (**self).durability()
    }
}
