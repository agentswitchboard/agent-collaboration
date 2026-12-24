use super::*;
use crate::test_fixtures::id;
use switchboard_credential_custody::MemorySecretCustodyBackend;

fn store() -> CustodyStoreId {
    CustodyStoreId::new_v7_from(1, [5; 10])
}

fn token(text: &str) -> HarnessToken {
    HarnessToken::copy_from(text).unwrap()
}

#[test]
fn seals_rotates_and_reopens_under_the_fixed_revision() {
    let backend = MemorySecretCustodyBackend::default();
    assert!(load(&backend, store(), id(1)).unwrap().is_none());
    assert_eq!(backend.account_count(), 0, "a read creates no key");
    seal(&backend, store(), id(1), &token("first-canary")).unwrap();
    assert_eq!(
        load(&backend, store(), id(1))
            .unwrap()
            .unwrap()
            .expose_secret(),
        "first-canary"
    );
    seal(&backend, store(), id(1), &token("second-canary")).unwrap();
    assert_eq!(
        load(&backend, store(), id(1))
            .unwrap()
            .unwrap()
            .expose_secret(),
        "second-canary"
    );
    assert!(load(&backend, store(), id(2)).unwrap().is_none());
    let sealed = backend
        .read_secret(&CustodyAccountKey::harness_token(id(1)))
        .unwrap()
        .unwrap();
    assert!(!sealed.windows(6).any(|w| w == b"second"));
    assert!(delete(&backend, id(1)).unwrap());
    assert!(load(&backend, store(), id(1)).unwrap().is_none());
}

#[test]
fn tampered_swapped_or_keyless_records_fail_closed() {
    let backend = MemorySecretCustodyBackend::default();
    seal(&backend, store(), id(1), &token("one-canary")).unwrap();
    seal(&backend, store(), id(2), &token("two-canary")).unwrap();
    let account = CustodyAccountKey::harness_token(id(1));
    let mut sealed = backend.read_secret(&account).unwrap().unwrap().to_vec();
    let last = sealed.len() - 1;
    sealed[last] ^= 1;
    backend.put_secret(&account, &sealed).unwrap();
    assert!(load(&backend, store(), id(1)).is_err());
    // Another profile's record under this profile's key fails its context check.
    let other = backend
        .read_secret(&CustodyAccountKey::harness_token(id(2)))
        .unwrap()
        .unwrap();
    backend.put_secret(&account, &other).unwrap();
    assert!(load(&backend, store(), id(1)).is_err());
    // A record whose data key is gone, or a different store's key, cannot open.
    assert!(load(&backend, CustodyStoreId::new_v7_from(1, [6; 10]), id(2)).is_err());
    backend
        .delete_secret(&CustodyAccountKey::core_data_key(store()))
        .unwrap();
    assert!(load(&backend, store(), id(2)).is_err());
}
