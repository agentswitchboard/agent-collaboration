use super::*;
use crate::{CustodyStoreId, DeterministicTestKeychainAccess};

#[test]
fn production_access_is_compiled_out() {
    assert!(matches!(
        production_platform_keychain_backend(),
        Err(CustodyError::TestKeychainAccessForbidden)
    ));
    #[cfg(target_os = "macos")]
    assert!(matches!(
        open_harness_keychain(std::path::Path::new("/unused"), 0),
        Err(CustodyError::TestKeychainAccessForbidden)
    ));
    assert_eq!(
        with_platform_keychain_for_production(|_| Ok(())),
        Err(CustodyError::TestKeychainAccessForbidden)
    );
}

#[test]
fn only_switchboard_items_can_be_created_and_updated() {
    let access = DeterministicTestKeychainAccess::default();
    let key = CustodyAccountKey::core_data_key(CustodyStoreId::generate(123).unwrap());
    assert_eq!(
        access.add_secret("codex-router", key.as_str(), b"s"),
        Err(KeychainAccessError::ServiceRejected)
    );
    assert!(
        access
            .add_secret(SWITCHBOARD_KEYCHAIN_SERVICE, "unknown", b"s")
            .is_err()
    );
    let backend = KeychainSecretCustodyBackend::new(access);
    assert_eq!(
        backend.write_secret_if_absent(&key, b"first").unwrap(),
        WriteOutcome::Created
    );
    assert_eq!(
        backend.write_secret_if_absent(&key, b"second").unwrap(),
        WriteOutcome::AlreadyPresent
    );
    assert_eq!(&**backend.read_secret(&key).unwrap().unwrap(), b"first");
    backend.put_secret(&key, b"third").unwrap();
    assert_eq!(&**backend.read_secret(&key).unwrap().unwrap(), b"third");
    assert!(backend.delete_secret(&key).unwrap());
    assert!(!backend.delete_secret(&key).unwrap());
}
