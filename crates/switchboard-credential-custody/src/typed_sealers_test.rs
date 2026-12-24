use super::*;
use crate::custody_backend::CustodyStoreId;
use crate::test_support::MemorySecretCustodyBackend;
use base64::{Engine as _, engine::general_purpose::STANDARD};

#[cfg(unix)]
#[test]
fn principal_binding_accepts_readable_router_root_but_requires_private_children() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use switchboard_account_contracts::LocalPrincipalDigest;

    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("router");
    std::fs::create_dir(&root).unwrap();
    let set_mode = |dir: &std::path::Path, mode| {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let custody = CoreDataKeyCustody::new(
        MemorySecretCustodyBackend::default(),
        CustodyStoreId::generate(100).unwrap(),
    );
    let sealer = HarnessTokenSealer::from_key(custody.load(DataKeyCreation::MayCreate).unwrap());
    let id = AccountProfileId::new_v7(100, [7; 10]);
    let bind = |dir: &std::path::Path, subject: &str| {
        sealer.bind_or_check_principal(dir, id, "cursor", subject, 100)
    };
    set_mode(&root, 0o755);
    assert_eq!(bind(&root, "first"), Ok(None));
    assert_eq!(bind(&root, "first"), Ok(None));
    assert_eq!(
        bind(&root, "other"),
        Ok(Some(
            LocalPrincipalDigest::try_from("first".to_owned()).unwrap()
        ))
    );
    assert_eq!(
        root.metadata().unwrap().permissions().mode() & 0o7777,
        0o755
    );
    let bindings = root.join("harness-principal-bindings");
    assert_eq!(
        bindings.metadata().unwrap().permissions().mode() & 0o7777,
        0o700
    );
    for mode in [0o775, 0o777] {
        set_mode(&root, mode);
        assert_eq!(bind(&root, "first"), Err(CustodyError::UnsafeStorage));
    }
    set_mode(&root, 0o700);
    assert_eq!(bind(&root, "first"), Ok(None));
    let alias = base.join("alias");
    symlink(&root, &alias).unwrap();
    for path in [
        alias,
        root.join("../router"),
        std::path::PathBuf::from("router"),
    ] {
        assert_eq!(bind(&path, "first"), Err(CustodyError::UnsafeStorage));
    }
    set_mode(&bindings, 0o755);
    assert_eq!(bind(&root, "first"), Err(CustodyError::UnsafeStorage));
}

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
