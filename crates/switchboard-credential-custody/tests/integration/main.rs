#![cfg(test)]

#[cfg(unix)]
mod sealed_storage;
#[cfg(unix)]
mod typed_credentials;

use switchboard_account_contracts::AccountProfileId;
use switchboard_credential_custody::{
    CustodyAccountKey, CustodyStoreId, SWITCHBOARD_KEYCHAIN_SERVICE,
};

const ID: &str = "018f0011-2233-7444-8555-66778899aabb";

#[test]
fn service_and_account_names_have_one_canonical_spelling() {
    assert_eq!(
        SWITCHBOARD_KEYCHAIN_SERVICE,
        "dev.shravansunder.switchboard"
    );
    let store = CustodyStoreId::parse_canonical(ID).unwrap();
    let profile = AccountProfileId::try_from(ID.to_owned()).unwrap();
    for (key, prefix) in [
        (CustodyAccountKey::core_data_key(store), "core-data-key:"),
        (CustodyAccountKey::harness_token(profile), "harness-token:"),
        (
            CustodyAccountKey::machine_handoff_sign_key(store),
            "machine-handoff-sign-key:",
        ),
    ] {
        assert_eq!(key.as_str(), format!("{prefix}{ID}"));
        assert_eq!(CustodyAccountKey::parse(key.as_str()).unwrap(), key);
        for invalid in [
            String::new(),
            ID.to_uppercase(),
            ID.replace('-', ""),
            ID.replace("-7444", "-6444"),
            ID.replace("-8555", "-c555"),
            format!("{ID}/part"),
        ] {
            assert!(CustodyStoreId::parse_canonical(&invalid).is_err());
            assert!(CustodyAccountKey::parse(&format!("{prefix}{invalid}")).is_err());
        }
    }
    assert!(CustodyAccountKey::parse(&format!("legacy:{ID}")).is_err());
    assert_eq!(
        CustodyStoreId::parse_canonical(&CustodyStoreId::generate(123).unwrap().to_string())
            .unwrap()
            .as_bytes()
            .len(),
        16
    );
}

#[cfg(feature = "keychain-test-guard")]
#[test]
fn guarded_library_refuses_the_platform_before_invoking_the_caller() {
    use switchboard_credential_custody::{CustodyError, with_platform_keychain_for_production};
    assert_eq!(
        with_platform_keychain_for_production(|_| Ok(())),
        Err(CustodyError::TestKeychainAccessForbidden)
    );
}

#[cfg(feature = "test-support")]
#[test]
fn public_handoff_consumes_the_challenge_once() {
    use switchboard_account_contracts::{AccountHarnessKind, CeremonyId, OnboardingMethod};
    use switchboard_credential_custody::{
        CustodyDurability, CustodyError, MachineHandoffKeyCustody, MemorySecretCustodyBackend,
        OnboardingEnvelopeOpener, SecretCustodyBackend, seal_onboarding_secret_for_challenge,
    };
    let backend = MemorySecretCustodyBackend::default();
    assert_eq!(backend.durability(), CustodyDurability::MemoryOnly);
    let key = MachineHandoffKeyCustody::new(&backend, CustodyStoreId::generate(123).unwrap())
        .load_or_create()
        .unwrap();
    let key = std::sync::Arc::new(key);
    let mut opener = OnboardingEnvelopeOpener::new(key.clone());
    let challenge = opener
        .begin_ceremony(
            CeremonyId::new_v7(1, [2; 10]),
            ID.parse().unwrap(),
            AccountHarnessKind::Claude,
            OnboardingMethod::SetupToken,
            None,
            20,
            1,
        )
        .unwrap();
    let envelope =
        seal_onboarding_secret_for_challenge(key.public_key_bytes(), &challenge, "setup").unwrap();
    assert_eq!(
        opener.open_envelope(&envelope, 2).unwrap().expose_secret(),
        "setup"
    );
    assert_eq!(
        opener.open_envelope(&envelope, 3).unwrap_err(),
        CustodyError::CeremonyNotFound
    );
}

#[test]
fn store_id_generation_is_bounded_and_uses_the_supplied_time_and_entropy() {
    assert!(CustodyStoreId::generate(-1).is_err());
    assert!(CustodyStoreId::generate(9_007_199_254_740_992).is_err());
    assert!(CustodyStoreId::generate(9_007_199_254_740_991).is_ok());
    assert_eq!(
        CustodyStoreId::new_v7_from(1, [0; 10]).to_string(),
        "00000000-0001-7000-8000-000000000000"
    );
    assert_ne!(
        CustodyStoreId::generate(0).unwrap(),
        CustodyStoreId::generate(0).unwrap()
    );
}
