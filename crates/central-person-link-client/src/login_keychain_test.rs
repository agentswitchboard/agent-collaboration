use security_framework::os::macos::keychain::CreateOptions;

use super::*;
use crate::{
    dpop_proof::{DpopKey, sha256_base64url},
    fleet_credential::{CachedFleetAccess, StoredFleetCredential, decode_item, encode_item},
};

fn isolated_keychain() -> (tempfile::TempDir, SecKeychain) {
    let directory = tempfile::tempdir().unwrap();
    let keychain = CreateOptions::new()
        .password("disposable test keychain")
        .create(directory.path().join("central-login.keychain"))
        .unwrap();
    (directory, keychain)
}

fn fixture_item(account: &str) -> LoginKeychainCredential {
    LoginKeychainCredential {
        account: account.into(),
        refresh_lock: PathBuf::from("/nonexistent/central-login.lock"),
    }
}

fn fixture_target(issuer: &str, client: &str) -> FleetTarget {
    FleetTarget::from_json(
        serde_json::json!({
            "issuer": issuer,
            "organizationId": "019f0000-0000-7000-8000-00000000b201",
            "centralAdminAudience": "https://central.example.invalid/admin",
            "centralPublicOrigin": "https://central.example.invalid",
            "ownerFleetCliClientId": client,
        })
        .to_string()
        .as_bytes(),
    )
    .unwrap()
}

#[test]
fn refresh_lock_follows_the_item_under_the_flavour_directory_without_naming_the_account() {
    let home = Path::new("/fixture-home");
    let issuer = "https://signin.example.invalid";
    let item = LoginKeychainCredential::for_target(&fixture_target(issuer, "owner"), home);
    let same_item = LoginKeychainCredential::for_target(&fixture_target(issuer, "owner"), home);
    let other_client = LoginKeychainCredential::for_target(&fixture_target(issuer, "other"), home);

    let path = item.refresh_lock_path();
    assert_eq!(path, same_item.refresh_lock_path());
    assert_ne!(path, other_client.refresh_lock_path());
    assert_eq!(
        path.parent(),
        Some(home.join(REFRESH_LOCK_DIRECTORY).as_path())
    );
    // A debug build's item must not share a lock with the released build's item.
    assert_eq!(
        FLEET_SERVICE.ends_with(".debug"),
        REFRESH_LOCK_DIRECTORY == ".codex-router-debug"
    );
    let name = path.file_name().unwrap().to_str().unwrap();
    assert_eq!(name, "central-login-1bb2816546c62651718981b5720fe514.lock");
    assert!(!name.contains("signin.example.invalid"));
}

#[test]
fn version_label_uses_the_full_unpadded_sha512() {
    let expected =
        "3a81oZNherrMQXNJriBBMRLm-k6JqX6iCp7u5ktV05ohkpkqJ0_BqDa6PCOj_uu9RU1EI2Q86A4qmslPpUyknw";
    assert_eq!(version_label(b"abc"), format!("{FLEET_SERVICE}:{expected}"));
}

#[test]
fn keychain_update_that_ignores_the_expected_value_would_overwrite_a_newer_item() {
    let (_directory, keychain) = isolated_keychain();
    let item = fixture_item("fixture-issuer|fixture-client");
    assert!(item.load_from(&keychain).unwrap().is_none());
    item.save_in(&keychain, ExpectedCredential::Absent, b"first")
        .unwrap();
    let predecessor = item.load_from(&keychain).unwrap().unwrap();

    item.save_in(
        &keychain,
        ExpectedCredential::Observed(&predecessor),
        b"next",
    )
    .unwrap();

    assert!(matches!(
        item.save_in(
            &keychain,
            ExpectedCredential::Observed(&predecessor),
            b"stale"
        ),
        Err(FleetCredentialError::Changed)
    ));
    assert!(matches!(
        item.save_in(&keychain, ExpectedCredential::Absent, b"stale"),
        Err(FleetCredentialError::Changed)
    ));
    assert_eq!(
        item.load_from(&keychain).unwrap().unwrap().bytes.as_slice(),
        b"next"
    );
}

#[test]
fn using_the_node_service_would_read_and_change_the_node_item() {
    let (_directory, keychain) = isolated_keychain();
    let account = "fixture-issuer|fixture-client";
    let node_service = "dev.switchboard.fleet-cli";
    keychain
        .set_generic_password(node_service, account, b"node fixture")
        .unwrap();
    let item = fixture_item(account);

    assert!(item.load_from(&keychain).unwrap().is_none());
    item.save_in(&keychain, ExpectedCredential::Absent, b"rust fixture")
        .unwrap();

    let (node, _) = keychain
        .find_generic_password(node_service, account)
        .unwrap();
    assert_eq!(node.as_ref(), b"node fixture");
    assert_eq!(
        item.load_from(&keychain).unwrap().unwrap().bytes.as_slice(),
        b"rust fixture"
    );
}

fn seed_item(
    keychain: &SecKeychain,
    item: &LoginKeychainCredential,
    bytes: &[u8],
    label: Option<&str>,
) {
    let mut add = ItemAddOptions::new(ItemAddValue::Data {
        class: ItemClass::generic_password(),
        data: CFData::from_buffer(bytes),
    });
    add.set_location(Location::FileKeychain(keychain.clone()))
        .set_service(FLEET_SERVICE)
        .set_account_name(&item.account);
    if let Some(label) = label {
        add.set_label(label);
    }
    add.add().unwrap();
}

fn load_sha256_item(keychain: &SecKeychain, item: &LoginKeychainCredential) -> LoadedCredential {
    let label = format!("{FLEET_SERVICE}:{}", sha256_base64url(b"pre-cutover"));
    seed_item(keychain, item, b"pre-cutover", Some(&label));
    let loaded = item.load_from(keychain).unwrap().unwrap();
    assert_eq!(loaded.bytes.as_slice(), b"pre-cutover");
    assert_eq!(loaded.observed_label, Some(label));
    loaded
}

fn assert_sha512_item(loaded: &LoadedCredential, expected: &[u8]) {
    assert_eq!(loaded.bytes.as_slice(), expected);
    assert_eq!(loaded.observed_label, Some(version_label(expected)));
}

#[test]
fn refresh_matches_the_observed_sha256_label_and_writes_sha512() {
    let (_directory, keychain) = isolated_keychain();
    let item = fixture_item("refresh");
    let loaded = load_sha256_item(&keychain, &item);

    let saved = item
        .save_in(
            &keychain,
            ExpectedCredential::Observed(&loaded),
            b"refreshed",
        )
        .unwrap();

    assert_sha512_item(&saved, b"refreshed");
    assert_sha512_item(&item.load_from(&keychain).unwrap().unwrap(), b"refreshed");
}

#[test]
fn explicit_login_matches_the_observed_sha256_label_and_writes_sha512() {
    let (_directory, keychain) = isolated_keychain();
    let item = fixture_item("login");
    let loaded = load_sha256_item(&keychain, &item);

    let saved = item
        .save_in(
            &keychain,
            ExpectedCredential::ReplaceExisting(&loaded),
            b"logged-in",
        )
        .unwrap();

    assert_sha512_item(&saved, b"logged-in");
    assert_sha512_item(&item.load_from(&keychain).unwrap().unwrap(), b"logged-in");
}

#[test]
fn explicit_login_replaces_a_sha256_labeled_es256_item_with_a_reusable_ml_dsa_seed() {
    let (_directory, keychain) = isolated_keychain();
    let item = fixture_item("legacy-es256");
    let legacy = br#"{"state":"ready","private_key":"legacy-es256-key","refresh_token":"old-refresh","access":{"token":"old.access.token","expires_at_seconds":1900000300}}"#;
    let label = format!("{FLEET_SERVICE}:{}", sha256_base64url(legacy));
    seed_item(&keychain, &item, legacy, Some(&label));
    let loaded = item.load_from(&keychain).unwrap().unwrap();
    assert_eq!(loaded.bytes.as_slice(), legacy);
    assert_eq!(loaded.observed_label, Some(label));
    assert!(matches!(
        decode_item(&loaded.bytes),
        Err(FleetCredentialError::InvalidStoredCredential)
    ));

    let (key, ml_dsa_65_seed) = DpopKey::generate().unwrap();
    let encoded = encode_item(&StoredFleetCredential::Ready {
        ml_dsa_65_seed,
        refresh_token: Zeroizing::new("new-refresh".to_owned()),
        access: CachedFleetAccess {
            token: Zeroizing::new("new.access.token".to_owned()),
            expires_at_seconds: 1_900_000_300,
        },
    })
    .unwrap();
    let saved = item
        .save_in(
            &keychain,
            ExpectedCredential::ReplaceExisting(&loaded),
            &encoded,
        )
        .unwrap();
    assert_sha512_item(&saved, &encoded);
    assert!(matches!(
        item.save_in(
            &keychain,
            ExpectedCredential::ReplaceExisting(&loaded),
            legacy
        ),
        Err(FleetCredentialError::Changed)
    ));
    let reloaded = item.load_from(&keychain).unwrap().unwrap();
    assert_sha512_item(&reloaded, &encoded);
    let StoredFleetCredential::Ready { ml_dsa_65_seed, .. } = decode_item(&reloaded.bytes).unwrap()
    else {
        panic!("explicit login must save a ready credential");
    };
    let imported = DpopKey::import(&ml_dsa_65_seed).unwrap();
    assert_eq!(imported.thumbprint().unwrap(), key.thumbprint().unwrap());
}

#[test]
fn a_changed_label_blocks_both_refresh_and_explicit_login() {
    let (_directory, keychain) = isolated_keychain();
    let item = fixture_item("concurrent-writer");
    let stale = load_sha256_item(&keychain, &item);
    item.save_in(&keychain, ExpectedCredential::Observed(&stale), b"newer")
        .unwrap();

    for expected in [
        ExpectedCredential::Observed(&stale),
        ExpectedCredential::ReplaceExisting(&stale),
    ] {
        assert!(matches!(
            item.save_in(&keychain, expected, b"race"),
            Err(FleetCredentialError::Changed)
        ));
        assert_sha512_item(&item.load_from(&keychain).unwrap().unwrap(), b"newer");
    }
}

#[test]
fn only_explicit_login_can_replace_an_unlabeled_item() {
    let (_directory, keychain) = isolated_keychain();
    for (account, label) in [("omitted-label", None), ("empty-label", Some(""))] {
        let item = fixture_item(account);
        seed_item(&keychain, &item, b"pre-cutover", label);
        let unlabeled = item.load_from(&keychain).unwrap().unwrap();
        assert_eq!(unlabeled.observed_label, None);
        assert_eq!(unlabeled.bytes.as_slice(), b"pre-cutover");

        assert!(matches!(
            item.save_in(
                &keychain,
                ExpectedCredential::Observed(&unlabeled),
                b"refresh-attempt"
            ),
            Err(FleetCredentialError::Changed)
        ));
        let unchanged = item.load_from(&keychain).unwrap().unwrap();
        assert_eq!(unchanged.bytes.as_slice(), b"pre-cutover");
        assert_eq!(unchanged.observed_label, None);

        let saved = item
            .save_in(
                &keychain,
                ExpectedCredential::ReplaceExisting(&unlabeled),
                b"login-replacement",
            )
            .unwrap();
        assert_sha512_item(&saved, b"login-replacement");
        assert_sha512_item(
            &item.load_from(&keychain).unwrap().unwrap(),
            b"login-replacement",
        );
    }
}
