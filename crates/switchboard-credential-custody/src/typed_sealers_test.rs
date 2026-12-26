use super::*;
use crate::custody_backend::CustodyStoreId;
use crate::test_support::MemorySecretCustodyBackend;
use base64::{Engine as _, engine::general_purpose::STANDARD};

// Independently encoded in Node with key 05*32, nonce 09*12 and a 16-byte tag.
#[test]
fn fixed_v1_credentials_open_only_with_the_expected_domain_and_field_encoding() {
    const ID: &str = "018f0011-2233-7444-8555-66778899aabb";
    let store = CustodyStoreId::parse_canonical(ID).unwrap();
    let custody = CoreDataKeyCustody::new(MemorySecretCustodyBackend::default(), store);
    custody
        .backend()
        .put_secret(&CustodyAccountKey::core_data_key(store), &[5; 32])
        .unwrap();
    let enrollment =
        EnrollmentRowSealer::from_key(custody.load(DataKeyCreation::MustExist).unwrap());
    let session = SessionSecretSealer::load(&custody).unwrap();
    let harness = HarnessTokenSealer::from_key(custody.load(DataKeyCreation::MustExist).unwrap());
    let row = EnrollmentRowContext::new(ID, ID, ID, "origin", 123).unwrap();
    let identity = SessionSecretContext::new(ID, ID, "agent", ID).unwrap();
    let token = HarnessTokenContext::new(
        AccountProfileId::try_from(ID.to_owned()).unwrap(),
        "claude",
        "setup",
        123,
    )
    .unwrap();
    let row_bytes = STANDARD
        .decode("AQkJCQkJCQkJCQkJCbXgXcQKlRgslGwHuB9DoK4mqC9Jd8/h")
        .unwrap();
    let session_bytes = STANDARD
        .decode("AQkJCQkJCQkJCQkJCbXgXcQKlRhk00YmH69VZjCyhZxKbFV1")
        .unwrap();
    let token_bytes = STANDARD
        .decode("AQkJCQkJCQkJCQkJCbXgXcQKlRiJEcaacxx1gNou8uyFIKan")
        .unwrap();
    assert_eq!(
        enrollment.open(&row, &row_bytes).unwrap().expose_secret(),
        "fixture"
    );
    assert_eq!(
        session
            .open(&identity, &session_bytes)
            .unwrap()
            .expose_secret(),
        "fixture"
    );
    assert_eq!(
        harness.open(&token, &token_bytes).unwrap().expose_secret(),
        "fixture"
    );
    assert!(harness.open(&token, &row_bytes).is_err());
    assert!(harness.open(&token, &session_bytes).is_err());
    assert!(enrollment.open(&row, &token_bytes).is_err());
    assert!(session.open(&identity, &token_bytes).is_err());
}

#[test]
fn uncommitted_token_restore_preserves_previous_bytes_or_absence() {
    use crate::{
        CustodyAccountKey, MemorySecretCustodyBackend, SealedTokenRestore, SecretCustodyBackend,
    };
    let backend = std::sync::Arc::new(MemorySecretCustodyBackend::default());
    let profile = switchboard_account_contracts::AccountProfileId::new_v7(1, [1; 10]);
    let account = CustodyAccountKey::harness_token(profile);
    let undo = SealedTokenRestore::capture(backend.clone(), profile).unwrap();
    backend.put_secret(&account, b"new").unwrap();
    undo.restore().unwrap();
    assert!(backend.read_secret(&account).unwrap().is_none());
    backend.put_secret(&account, b"old").unwrap();
    let undo = SealedTokenRestore::capture(backend.clone(), profile).unwrap();
    backend.put_secret(&account, b"new").unwrap();
    drop(undo);
    assert_eq!(
        backend.read_secret(&account).unwrap().unwrap().as_slice(),
        b"old"
    );
    let undo = SealedTokenRestore::capture(backend.clone(), profile).unwrap();
    backend.put_secret(&account, b"new").unwrap();
    undo.commit();
    assert_eq!(
        backend.read_secret(&account).unwrap().unwrap().as_slice(),
        b"new"
    );
}
