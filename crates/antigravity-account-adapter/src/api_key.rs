//! Sealed personal `GEMINI_API_KEY` custody. Commercial credentials never enter it.
use crate::AntigravityAdapterError as Error;
use switchboard_account_contracts::AccountProfileId;
use switchboard_credential_custody::{
    CoreDataKeyCustody, CustodyAccountKey, CustodyError, CustodyStoreId, DataKeyCreation,
    HarnessToken, HarnessTokenContext, HarnessTokenSealer, SecretCustodyBackend,
};

pub const GEMINI_API_KEY_HARNESS_TAG: &str = "antigravity";
pub const GEMINI_API_KEY_KIND: &str = "gemini-api-key";
/// A fixed schema revision keeps the sealed context identical across adapter restarts.
/// Rotation replaces the record under the same context.
pub const GEMINI_API_KEY_SCHEMA_REVISION: u64 = 1;

fn context(profile_id: AccountProfileId) -> Result<HarnessTokenContext, Error> {
    Ok(HarnessTokenContext::new(
        profile_id,
        GEMINI_API_KEY_HARNESS_TAG,
        GEMINI_API_KEY_KIND,
        GEMINI_API_KEY_SCHEMA_REVISION,
    )?)
}

pub(crate) fn seal(
    backend: &dyn SecretCustodyBackend,
    store: CustodyStoreId,
    profile_id: AccountProfileId,
    key: &HarnessToken,
) -> Result<(), Error> {
    let data_key = CoreDataKeyCustody::new(backend, store).load(DataKeyCreation::MayCreate)?;
    HarnessTokenSealer::from_key(data_key).store_sealed_token(
        backend,
        &context(profile_id)?,
        key,
    )?;
    Ok(())
}

/// `Ok(None)` only when no record exists. A record that cannot be opened, or a record
/// without its data key, fails closed.
pub(crate) fn load(
    backend: &dyn SecretCustodyBackend,
    store: CustodyStoreId,
    profile_id: AccountProfileId,
) -> Result<Option<HarnessToken>, Error> {
    if backend
        .read_secret(&CustodyAccountKey::harness_token(profile_id))?
        .is_none()
    {
        return Ok(None);
    }
    let data_key = CoreDataKeyCustody::new(backend, store).load(DataKeyCreation::MustExist)?;
    match HarnessTokenSealer::from_key(data_key)
        .load_sealed_token(backend, &context(profile_id)?)?
    {
        Some(key) => Ok(Some(key)),
        // The record was present a moment ago; a vanished record is not a clean absence.
        None => Err(Error::Custody(CustodyError::KeyMissing)),
    }
}

pub(crate) fn delete(
    backend: &dyn SecretCustodyBackend,
    profile_id: AccountProfileId,
) -> Result<bool, Error> {
    Ok(backend.delete_secret(&CustodyAccountKey::harness_token(profile_id))?)
}

#[cfg(test)]
#[path = "api_key_test.rs"]
mod tests;
