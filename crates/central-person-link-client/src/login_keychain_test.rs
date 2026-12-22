use security_framework::os::macos::keychain::CreateOptions;

use super::*;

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
    item.save_in(&keychain, None, b"first").unwrap();
    let predecessor = item.load_from(&keychain).unwrap().unwrap();

    item.save_in(&keychain, Some(&predecessor), b"next")
        .unwrap();

    assert_eq!(
        item.save_in(&keychain, Some(&predecessor), b"stale"),
        Err(FleetCredentialError::Changed)
    );
    assert_eq!(
        item.save_in(&keychain, None, b"stale"),
        Err(FleetCredentialError::Changed)
    );
    assert_eq!(
        item.load_from(&keychain).unwrap().unwrap().as_slice(),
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
    item.save_in(&keychain, None, b"rust fixture").unwrap();

    let (node, _) = keychain
        .find_generic_password(node_service, account)
        .unwrap();
    assert_eq!(node.as_ref(), b"node fixture");
    assert_eq!(
        item.load_from(&keychain).unwrap().unwrap().as_slice(),
        b"rust fixture"
    );
}
