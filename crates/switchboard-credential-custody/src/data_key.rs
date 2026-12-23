use crate::custody_backend::{
    CustodyAccountKey, CustodyStoreId, SecretCustodyBackend, WriteOutcome,
};
use crate::{error::CustodyError, sealed_envelope::random_bytes};
use zeroize::Zeroizing;

pub struct CoreDataKey(pub(crate) Zeroizing<[u8; 32]>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataKeyCreation {
    MayCreate,
    MustExist,
}

pub struct CoreDataKeyCustody<B: SecretCustodyBackend> {
    backend: B,
    store_id: CustodyStoreId,
}

impl<B: SecretCustodyBackend> CoreDataKeyCustody<B> {
    pub fn new(backend: B, store_id: CustodyStoreId) -> Self {
        Self { backend, store_id }
    }
    pub fn backend(&self) -> &B {
        &self.backend
    }
    pub fn load(&self, creation: DataKeyCreation) -> Result<CoreDataKey, CustodyError> {
        load_key(
            &self.backend,
            &CustodyAccountKey::core_data_key(self.store_id),
            creation,
        )
        .map(CoreDataKey)
    }
}

pub(crate) fn load_key(
    backend: &dyn SecretCustodyBackend,
    account: &CustodyAccountKey,
    creation: DataKeyCreation,
) -> Result<Zeroizing<[u8; 32]>, CustodyError> {
    let bytes = match backend.read_secret(account)? {
        Some(bytes) => bytes,
        None if creation == DataKeyCreation::MustExist => return Err(CustodyError::KeyMissing),
        None => {
            let generated = random_bytes::<32>()?;
            match backend.write_secret_if_absent(account, generated.as_ref())? {
                WriteOutcome::Created => return Ok(generated),
                WriteOutcome::AlreadyPresent => backend
                    .read_secret(account)?
                    .ok_or(CustodyError::KeyMissing)?,
            }
        }
    };
    let mut key = Zeroizing::new([0; 32]);
    if bytes.len() != key.len() {
        return Err(CustodyError::InvalidKey);
    }
    key.copy_from_slice(&bytes);
    Ok(key)
}
