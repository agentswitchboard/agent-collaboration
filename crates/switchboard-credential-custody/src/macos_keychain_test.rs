use super::*;
use crate::{
    CustodyAccountKey, CustodyStoreId, KeychainAccess, KeychainSecretCustodyBackend,
    SecretCustodyBackend, WriteOutcome,
};
use security_framework::os::macos::keychain::CreateOptions;
use zeroize::Zeroizing;

struct TemporaryAccess(SecKeychain);
impl KeychainAccess for TemporaryAccess {
    fn read_secret(
        &self,
        service: &str,
        account: &str,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, KeychainAccessError> {
        validate_item(service, account)?;
        match self.0.find_generic_password(service, account) {
            Ok((secret, _)) => Ok(Some(Zeroizing::new(secret.to_owned()))),
            Err(e) if e.code() == -25300 => Ok(None),
            Err(e) => Err(unavailable(e)),
        }
    }
    fn add_secret(
        &self,
        service: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<(), KeychainAccessError> {
        write_item(&self.0, service, account, secret, false)
    }
    fn put_secret(
        &self,
        service: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<(), KeychainAccessError> {
        write_item(&self.0, service, account, secret, true)
    }
    fn delete_secret(&self, service: &str, account: &str) -> Result<bool, KeychainAccessError> {
        delete_item(&self.0, service, account)
    }
}

#[test]
fn temporary_keychain_confines_every_operation_without_user_interaction() {
    let _interaction = SecKeychain::disable_user_interaction().unwrap();
    assert!(!SecKeychain::user_interaction_allowed().unwrap());
    let dir = tempfile::TempDir::new_in("/private/tmp").unwrap();
    let path = dir.path().join("switchboard-test.keychain");
    let password = Zeroizing::new(CustodyStoreId::generate(1).unwrap().to_string());
    let mut chain = CreateOptions::new()
        .password(&password)
        .prompt_user(false)
        .create(path)
        .unwrap();
    chain.unlock(Some(&password)).unwrap();
    let access = TemporaryAccess(chain);
    let key = CustodyAccountKey::machine_handoff_sign_key(CustodyStoreId::generate(123).unwrap());
    let name = key.as_str();
    assert_eq!(
        access.read_secret("codex-router", name).unwrap_err(),
        KeychainAccessError::ServiceRejected
    );
    assert_eq!(
        access.add_secret("codex-router", name, b"a").unwrap_err(),
        KeychainAccessError::ServiceRejected
    );
    assert_eq!(
        access.put_secret("codex-router", name, b"a").unwrap_err(),
        KeychainAccessError::ServiceRejected
    );
    assert_eq!(
        access.delete_secret("codex-router", name).unwrap_err(),
        KeychainAccessError::ServiceRejected
    );
    let backend = KeychainSecretCustodyBackend::new(access);
    assert!(backend.read_secret(&key).unwrap().is_none());
    assert_eq!(
        backend.write_secret_if_absent(&key, b"first").unwrap(),
        WriteOutcome::Created
    );
    assert_eq!(
        backend.write_secret_if_absent(&key, b"other").unwrap(),
        WriteOutcome::AlreadyPresent
    );
    assert_eq!(&**backend.read_secret(&key).unwrap().unwrap(), b"first");
    backend.put_secret(&key, b"replacement").unwrap();
    assert_eq!(
        &**backend.read_secret(&key).unwrap().unwrap(),
        b"replacement"
    );
    assert!(backend.delete_secret(&key).unwrap());
    assert!(backend.read_secret(&key).unwrap().is_none());
    assert!(!backend.delete_secret(&key).unwrap());
}
