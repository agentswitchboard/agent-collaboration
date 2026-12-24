#![cfg(test)]

#[cfg(unix)]
mod sealed_storage;
#[cfg(unix)]
mod typed_credentials;

use std::{
    future::Future,
    pin::pin,
    task::{Context, Poll, Waker},
};
use switchboard_account_contracts::{
    AccountCredentialCustodyPort, AccountHarnessKind, AccountProfile, AccountProfileId,
    CommercialLeaseOutcome, CredentialClass, ProfileAdminStatus, ProfileHomeKind, ProfileLabel,
};
use switchboard_credential_custody::{
    CustodyAccountKey, CustodyStoreId, HeldVaultCustodyPort, SWITCHBOARD_KEYCHAIN_SERVICE,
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

fn acquire(credential: CredentialClass) -> CommercialLeaseOutcome {
    let profile = AccountProfile {
        profile_id: AccountProfileId::new_v7(1, [1; 10]),
        label: ProfileLabel::try_from("test".to_owned()).unwrap(),
        harness: AccountHarnessKind::Claude,
        home: ProfileHomeKind::ManagedIsolated,
        credential,
        admin_status: ProfileAdminStatus::Enabled,
        credit_usage_policy: switchboard_account_contracts::CreditUsagePolicy::Disallow,
        weekly_quota_floor_bps: None,
        created_at_ms: 0,
        updated_at_ms: 0,
        principal_slot_id: None,
    };
    let future = pin!(HeldVaultCustodyPort.acquire_commercial_lease(&profile));
    let Poll::Ready(outcome) = future.poll(&mut Context::from_waker(Waker::noop())) else {
        panic!("held port must resolve immediately")
    };
    outcome.unwrap()
}

#[test]
fn held_vault_delivers_no_commercial_or_personal_credential() {
    const NAMES: [&str; 6] = [
        "ANTHROPIC_API_KEY",
        "OPENAI_API_KEY",
        "XAI_API_KEY",
        "GEMINI_API_KEY",
        "AWS_ACCESS_KEY_ID",
        "CURSOR_API_KEY",
    ];
    const CHILD: &str = "SWITCHBOARD_HELD_VAULT_TEST_CHILD";
    const SUCCESS: &str = "held-vault-child-checked-both-classes";
    if std::env::var_os(CHILD).is_none() {
        let selector = module_path!()
            .split("::")
            .skip(1)
            .chain(["held_vault_delivers_no_commercial_or_personal_credential"])
            .collect::<Vec<_>>()
            .join("::");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &selector, "--nocapture"])
            .env(CHILD, "1")
            .envs(NAMES.map(|key| (key, "synthetic-test-value")))
            .output()
            .unwrap();
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .any(|line| line.contains(SUCCESS)),
            "held-vault child failed or matched zero tests"
        );
        return;
    }
    for key in NAMES {
        assert!(std::env::var(key).is_ok_and(|value| value == "synthetic-test-value"));
    }
    assert!(matches!(
        acquire(CredentialClass::OrgCommercial {
            organization_id: ID.to_owned(),
            workspace_id: ID.parse().unwrap()
        }),
        CommercialLeaseOutcome::HeldVaultSeamUnavailable
    ));
    assert!(
        matches!(acquire(CredentialClass::Personal{owner_person_id:ID.parse().unwrap()}),CommercialLeaseOutcome::Refused{reason} if reason=="personal profile does not acquire a commercial vault lease")
    );
    println!("{SUCCESS}");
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
    use switchboard_account_contracts::{CeremonyId, OnboardingMethod};
    use switchboard_credential_custody::{
        CustodyDurability, CustodyError, MachineHandoffKeyCustody, MemorySecretCustodyBackend,
        OnboardingEnvelopeOpener, SecretCustodyBackend, seal_onboarding_secret_for_challenge,
    };
    let backend = MemorySecretCustodyBackend::default();
    assert_eq!(backend.durability(), CustodyDurability::MemoryOnly);
    let key = MachineHandoffKeyCustody::new(&backend, CustodyStoreId::generate(123).unwrap())
        .load_or_create()
        .unwrap();
    let mut opener = OnboardingEnvelopeOpener::new(&key);
    let challenge = opener
        .begin_ceremony(
            CeremonyId::new_v7(1, [2; 10]),
            ID.parse().unwrap(),
            AccountHarnessKind::Claude,
            OnboardingMethod::SetupToken,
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
