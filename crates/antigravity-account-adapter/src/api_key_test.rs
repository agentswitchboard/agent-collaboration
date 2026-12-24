use super::*;
use crate::test_fixtures::id;
use switchboard_credential_custody::MemorySecretCustodyBackend;

fn store() -> CustodyStoreId {
    CustodyStoreId::new_v7_from(1, [5; 10])
}

fn key(text: &str) -> HarnessToken {
    HarnessToken::copy_from(text).unwrap()
}

#[test]
fn seals_rotates_and_reopens_under_the_fixed_revision() {
    let backend = MemorySecretCustodyBackend::default();
    assert!(load(&backend, store(), id(1)).unwrap().is_none());
    assert_eq!(backend.account_count(), 0, "a read creates no key");
    seal(&backend, store(), id(1), &key("AIza-first-canary")).unwrap();
    assert_eq!(
        load(&backend, store(), id(1))
            .unwrap()
            .unwrap()
            .expose_secret(),
        "AIza-first-canary"
    );
    seal(&backend, store(), id(1), &key("AIza-second-canary")).unwrap();
    assert_eq!(
        load(&backend, store(), id(1))
            .unwrap()
            .unwrap()
            .expose_secret(),
        "AIza-second-canary"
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
    seal(&backend, store(), id(1), &key("AIza-one-canary")).unwrap();
    seal(&backend, store(), id(2), &key("AIza-two-canary")).unwrap();
    let account = CustodyAccountKey::harness_token(id(1));
    let mut sealed = backend.read_secret(&account).unwrap().unwrap().to_vec();
    let last = sealed.len() - 1;
    sealed[last] ^= 1;
    backend.put_secret(&account, &sealed).unwrap();
    assert!(matches!(
        load(&backend, store(), id(1)),
        Err(Error::Custody(_))
    ));
    // Another profile's record under this profile's key fails its context check.
    let other = backend
        .read_secret(&CustodyAccountKey::harness_token(id(2)))
        .unwrap()
        .unwrap();
    backend.put_secret(&account, &other).unwrap();
    assert!(matches!(
        load(&backend, store(), id(1)),
        Err(Error::Custody(_))
    ));
    // A record whose data key is gone, or a different store's key, cannot open.
    assert!(load(&backend, CustodyStoreId::new_v7_from(1, [6; 10]), id(2)).is_err());
    backend
        .delete_secret(&CustodyAccountKey::core_data_key(store()))
        .unwrap();
    assert!(matches!(
        load(&backend, store(), id(2)),
        Err(Error::Custody(_))
    ));
}

#[test]
fn a_claude_setup_token_record_never_opens_as_a_gemini_key() {
    let backend = MemorySecretCustodyBackend::default();
    let data_key = CoreDataKeyCustody::new(&backend, store())
        .load(DataKeyCreation::MayCreate)
        .unwrap();
    let claude = HarnessTokenContext::new(id(1), "claude", "setup-token", 1).unwrap();
    HarnessTokenSealer::from_key(data_key)
        .store_sealed_token(&backend, &claude, &key("sk-ant-oat-canary"))
        .unwrap();
    assert!(load(&backend, store(), id(1)).is_err());
}
