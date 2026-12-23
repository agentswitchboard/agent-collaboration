//! Sealed `claude setup-token` custody for personal profiles.
use crate::ClaudeAdapterError as Error;
use switchboard_account_contracts::AccountProfileId;
use switchboard_credential_custody::{
    CoreDataKeyCustody, CustodyAccountKey, CustodyError, CustodyStoreId, DataKeyCreation,
    HarnessToken, HarnessTokenContext, HarnessTokenSealer, SecretCustodyBackend,
};

pub const SETUP_TOKEN_HARNESS_TAG: &str = "claude";
pub const SETUP_TOKEN_KIND: &str = "setup-token";
/// A fixed schema revision keeps the sealed context identical across adapter restarts.
/// Rotation replaces the record under the same context.
pub const SETUP_TOKEN_SCHEMA_REVISION: u64 = 1;

fn context(profile_id: AccountProfileId) -> Result<HarnessTokenContext, Error> {
    Ok(HarnessTokenContext::new(
        profile_id,
        SETUP_TOKEN_HARNESS_TAG,
        SETUP_TOKEN_KIND,
        SETUP_TOKEN_SCHEMA_REVISION,
    )?)
}

pub(crate) fn seal<K: SecretCustodyBackend>(
    backend: &K,
    store: CustodyStoreId,
    profile_id: AccountProfileId,
    token: &HarnessToken,
) -> Result<(), Error> {
    let key = CoreDataKeyCustody::new(backend, store).load(DataKeyCreation::MayCreate)?;
    HarnessTokenSealer::from_key(key).store_sealed_token(backend, &context(profile_id)?, token)?;
    Ok(())
}

/// `Ok(None)` only when no record exists. A record that cannot be opened, or a
/// record without its data key, fails closed.
pub(crate) fn load<K: SecretCustodyBackend>(
    backend: &K,
    store: CustodyStoreId,
    profile_id: AccountProfileId,
) -> Result<Option<HarnessToken>, Error> {
    if backend
        .read_secret(&CustodyAccountKey::harness_token(profile_id))?
        .is_none()
    {
        return Ok(None);
    }
    let key = CoreDataKeyCustody::new(backend, store).load(DataKeyCreation::MustExist)?;
    match HarnessTokenSealer::from_key(key).load_sealed_token(backend, &context(profile_id)?)? {
        Some(token) => Ok(Some(token)),
        // The record was present a moment ago; a vanished record is not a clean absence.
        None => Err(Error::Custody(CustodyError::KeyMissing)),
    }
}

pub(crate) fn delete<K: SecretCustodyBackend>(
    backend: &K,
    profile_id: AccountProfileId,
) -> Result<bool, Error> {
    Ok(backend.delete_secret(&CustodyAccountKey::harness_token(profile_id))?)
}

#[cfg(test)]
#[path = "setup_token_test.rs"]
mod tests;
