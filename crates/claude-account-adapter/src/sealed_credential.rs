//! A profile has one custody slot. Bind its contents to the immutable method.
use crate::ClaudeAdapterError as Error;
use switchboard_account_contracts::AccountProfileId;
use switchboard_credential_custody::{
    CoreDataKeyCustody, CustodyAccountKey, CustodyError, CustodyStoreId, DataKeyCreation,
    HarnessToken, HarnessTokenContext, HarnessTokenSealer, SecretCustodyBackend,
};

pub(crate) struct ClaudeCredentialKind {
    pub kind: &'static str,
    pub revision: u64,
}

impl ClaudeCredentialKind {
    fn context(&self, id: AccountProfileId) -> Result<HarnessTokenContext, Error> {
        Ok(HarnessTokenContext::new(
            id,
            "claude",
            self.kind,
            self.revision,
        )?)
    }

    pub(crate) fn seal(
        &self,
        backend: &dyn SecretCustodyBackend,
        store: CustodyStoreId,
        id: AccountProfileId,
        token: &HarnessToken,
    ) -> Result<(), Error> {
        if token.expose_secret().trim().is_empty()
            || token.expose_secret().chars().any(char::is_control)
        {
            return Err(Error::Custody(CustodyError::InvalidSecret));
        }
        let key = CoreDataKeyCustody::new(backend, store).load(DataKeyCreation::MayCreate)?;
        HarnessTokenSealer::from_key(key).store_sealed_token(backend, &self.context(id)?, token)?;
        Ok(())
    }

    pub(crate) fn load(
        &self,
        backend: &dyn SecretCustodyBackend,
        store: CustodyStoreId,
        id: AccountProfileId,
    ) -> Result<HarnessToken, Error> {
        let sealed = backend
            .read_secret(&CustodyAccountKey::harness_token(id))?
            .ok_or(Error::MissingCredential)?;
        let key = CoreDataKeyCustody::new(backend, store).load(DataKeyCreation::MustExist)?;
        Ok(HarnessTokenSealer::from_key(key).open(&self.context(id)?, &sealed)?)
    }
}

pub(crate) fn delete(
    backend: &dyn SecretCustodyBackend,
    id: AccountProfileId,
) -> Result<bool, Error> {
    Ok(backend.delete_secret(&CustodyAccountKey::harness_token(id))?)
}
