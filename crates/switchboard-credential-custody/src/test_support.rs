use crate::{
    custody_backend::{CustodyAccountKey, CustodyDurability, SecretCustodyBackend, WriteOutcome},
    error::{CustodyError, KeychainAccessError},
    keychain_backend::{KeychainAccess, validate_item},
};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    sync::Mutex,
};
use zeroize::Zeroizing;

#[derive(Default)]
pub struct MemorySecretCustodyBackend {
    secrets: Mutex<BTreeMap<String, Zeroizing<Vec<u8>>>>,
}

impl MemorySecretCustodyBackend {
    pub fn account_count(&self) -> usize {
        self.secrets.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
    pub fn remove_secret(&self, account: &CustodyAccountKey) -> Result<bool, CustodyError> {
        self.delete_secret(account)
    }
}

impl SecretCustodyBackend for MemorySecretCustodyBackend {
    fn read_secret(
        &self,
        account: &CustodyAccountKey,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, CustodyError> {
        Ok(self
            .secrets
            .lock()
            .map_err(|_| CustodyError::KeyUnavailable)?
            .get(account.as_str())
            .cloned())
    }
    fn write_secret_if_absent(
        &self,
        account: &CustodyAccountKey,
        secret: &[u8],
    ) -> Result<WriteOutcome, CustodyError> {
        let mut secrets = self
            .secrets
            .lock()
            .map_err(|_| CustodyError::KeyUnavailable)?;
        Ok(match secrets.entry(account.as_str().to_owned()) {
            Entry::Vacant(slot) => {
                slot.insert(Zeroizing::new(secret.to_vec()));
                WriteOutcome::Created
            }
            Entry::Occupied(_) => WriteOutcome::AlreadyPresent,
        })
    }
    fn put_secret(&self, account: &CustodyAccountKey, secret: &[u8]) -> Result<(), CustodyError> {
        self.secrets
            .lock()
            .map_err(|_| CustodyError::KeyUnavailable)?
            .insert(account.as_str().to_owned(), Zeroizing::new(secret.to_vec()));
        Ok(())
    }
    fn delete_secret(&self, account: &CustodyAccountKey) -> Result<bool, CustodyError> {
        Ok(self
            .secrets
            .lock()
            .map_err(|_| CustodyError::KeyUnavailable)?
            .remove(account.as_str())
            .is_some())
    }
    fn durability(&self) -> CustodyDurability {
        CustodyDurability::MemoryOnly
    }
}

#[derive(Default)]
pub struct DeterministicTestKeychainAccess(MemorySecretCustodyBackend);
impl KeychainAccess for DeterministicTestKeychainAccess {
    fn read_secret(
        &self,
        service: &str,
        account: &str,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, KeychainAccessError> {
        self.0
            .read_secret(&validate_item(service, account)?)
            .map_err(|_| KeychainAccessError::Unavailable)
    }
    fn add_secret(
        &self,
        service: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<(), KeychainAccessError> {
        match self
            .0
            .write_secret_if_absent(&validate_item(service, account)?, secret)
        {
            Ok(WriteOutcome::AlreadyPresent) => Err(KeychainAccessError::AlreadyExists),
            Ok(WriteOutcome::Created) => Ok(()),
            Err(_) => Err(KeychainAccessError::Unavailable),
        }
    }
    fn put_secret(
        &self,
        service: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<(), KeychainAccessError> {
        self.0
            .put_secret(&validate_item(service, account)?, secret)
            .map_err(|_| KeychainAccessError::Unavailable)
    }
    fn delete_secret(&self, service: &str, account: &str) -> Result<bool, KeychainAccessError> {
        self.0
            .delete_secret(&validate_item(service, account)?)
            .map_err(|_| KeychainAccessError::Unavailable)
    }
}
