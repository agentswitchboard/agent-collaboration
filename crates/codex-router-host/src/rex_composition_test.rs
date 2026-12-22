//! Exercise the Host lookup against stored credentials and an enrolled fixture Mac.
use super::{AdmittedSessionLookupPort, LocalAdmission, RexInteractiveHarness, SessionRef};
use codex_router_secret_store::{
    data_key_custody::KeychainDataKeyCustody, test_support::DeterministicTestKeychainAccess,
};
use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_central_tokio::test_support::start_session_link_fixture;
use router_clock::{ManualClock, RuntimeClock};
use std::sync::{Arc, OnceLock};
use switchboard_credentials_store::{
    CredentialsStore, SessionCredentialWrite, StoredCredentialHarness,
};
use switchboard_message_system::test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient};
use switchboard_session_registration::InteractiveSessionCredentials;
use tokio::sync::Mutex;

#[tokio::test]
async fn rex_local_admission_requires_active_matching_machine_program_and_endpoint() {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let server = &central;
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "rex-lookup",
        clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (id, bearer) = server
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000df12")
                .await
                .unwrap();
            (
                id.parse().unwrap(),
                switchboard_machine_enrollment::SecretValue::new(bearer).unwrap(),
            )
        },
    )
    .await;
    let dial = switchboard_central_link::DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .unwrap();
    let mac = enrolled
        .start(
            dial,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;
    let calls = mac.system.central_calls();
    let active = calls.current_local_enrollment().await.unwrap();
    let store = Arc::new(Mutex::new(
        CredentialsStore::open_in_directory_with_clock(enrolled.root(), clock.as_ref())
            .await
            .unwrap(),
    ));
    let sessions = Arc::new(OnceLock::from(InteractiveSessionCredentials::new(
        calls,
        KeychainDataKeyCustody::with_keychain(
            enrolled.root().join("secrets"),
            Arc::new(DeterministicTestKeychainAccess),
        ),
        store.clone(),
        None,
        clock.clone(),
    )));
    let lookup = LocalAdmission {
        sessions: Arc::downgrade(&sessions),
        store: Arc::new(OnceLock::from(store.clone())),
    };
    let address = |name: &str| SessionRef {
        machine_id: active.machine_id.clone(),
        session_id: name.parse().unwrap(),
    };
    let check = async |target: SessionRef, harness| {
        lookup
            .is_admitted_interactive_session(&target, harness)
            .await
            .unwrap()
    };
    let codex = RexInteractiveHarness::Codex;
    assert!(!check(address("absent"), codex).await);
    let current = active.enrollment_id.as_str();
    let stale = "019f0000-0000-7000-8000-00000000da99";
    assert_ne!(current, stale);
    for (index, (name, program, endpoint, enrollment)) in [
        (
            "valid",
            StoredCredentialHarness::Codex,
            "codex-local",
            current,
        ),
        (
            "wrong-program",
            StoredCredentialHarness::Claude,
            "codex-local",
            current,
        ),
        (
            "wrong-endpoint",
            StoredCredentialHarness::Codex,
            "claude-local",
            current,
        ),
        (
            "inactive",
            StoredCredentialHarness::Codex,
            "codex-local",
            stale,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let row = SessionCredentialWrite::new(
            format!("019f0000-0000-7000-8000-00000000da0{index}")
                .parse()
                .unwrap(),
            active.machine_id.clone(),
            active.organization_id.as_str().to_owned(),
            enrollment.to_owned(),
            SESSION_WORKSPACE.parse().unwrap(),
            program,
            "019f0000-0000-7000-8000-00000000da11".into(),
            endpoint.into(),
            address(name).session_id,
            vec![1; 32],
        )
        .unwrap();
        store
            .lock()
            .await
            .save_session_credential(&row, clock.utc_now().timestamp_millis())
            .await
            .unwrap();
        // The mismatched endpoint and program fixtures must reach the Host's own checks.
        assert_eq!(
            sessions
                .get()
                .unwrap()
                .holds_active_credential(&address(name).session_id)
                .await
                .unwrap(),
            enrollment == current
        );
        assert_eq!(check(address(name), codex).await, name == "valid", "{name}");
    }
    assert!(!check(address("valid"), RexInteractiveHarness::Claude).await);
    let mut foreign = address("valid");
    foreign.machine_id = "019f0000-0000-7000-8000-00000000da22".parse().unwrap();
    assert_ne!(foreign.machine_id, active.machine_id);
    assert!(!check(foreign, codex).await);
    drop(lookup);
    drop(sessions);
    drop(store);
    assert!(matches!(
        mac.system.close().await,
        switchboard_message_system::CloseReport::Closed
    ));
    central.close().await.unwrap();
}
