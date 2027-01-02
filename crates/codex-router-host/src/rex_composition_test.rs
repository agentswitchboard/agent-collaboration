//! Verify the Host maps all four Rex harnesses to session registration and releases its slot.
use super::{
    AdmittedSessionLookupPort, LocalAdmission, RexBindingStorePort, RexInteractiveHarness,
    SavedPanes, SavedRexPane, SessionRef,
};
use codex_router_secret_store::{
    data_key_custody::KeychainDataKeyCustody, test_support::DeterministicTestKeychainAccess,
};
use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_central_tokio::test_support::start_session_link_fixture;
use router_clock::{ClockNow, ManualClock};
use std::sync::{Arc, OnceLock};
use switchboard_credentials_store::{
    CredentialsStore, SessionCredentialWrite, StoredCredentialHarness,
};
use switchboard_message_system::test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient};
use switchboard_session_registration::InteractiveSessionCredentials;
use tokio::sync::Mutex;

#[tokio::test]
async fn rex_local_admission_maps_harnesses_and_holds_the_session_service_weakly() {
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
    };
    let saved = SavedPanes {
        credentials: Arc::downgrade(&store),
    };
    for (index, (harness, program, endpoint)) in [
        (
            RexInteractiveHarness::Codex,
            StoredCredentialHarness::Codex,
            "codex-local",
        ),
        (
            RexInteractiveHarness::Claude,
            StoredCredentialHarness::Claude,
            "claude-local",
        ),
        (
            RexInteractiveHarness::Antigravity,
            StoredCredentialHarness::Antigravity,
            "antigravity-local",
        ),
        (
            RexInteractiveHarness::Cursor,
            StoredCredentialHarness::Cursor,
            "cursor-local",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let target = SessionRef {
            machine_id: active.machine_id.clone(),
            session_id: format!("interactive-{index}").parse().unwrap(),
        };
        let row = SessionCredentialWrite::new(
            format!("019f0000-0000-7000-8000-00000000da0{index}")
                .parse()
                .unwrap(),
            target.machine_id.clone(),
            active.organization_id.as_str().to_owned(),
            active.enrollment_id.as_str().to_owned(),
            SESSION_WORKSPACE.parse().unwrap(),
            program,
            "019f0000-0000-7000-8000-00000000da11".into(),
            endpoint.into(),
            target.session_id.clone(),
            vec![1; 32],
        )
        .unwrap();
        store
            .lock()
            .await
            .save_session_credential(&row, clock.utc_now().timestamp_millis())
            .await
            .unwrap();
        assert!(
            lookup
                .is_admitted_interactive_session(&target, harness)
                .await
                .unwrap()
        );
        let pane = SavedRexPane {
            binding_id: format!("019f0000-0000-7000-8000-00000000db0{index}")
                .parse()
                .unwrap(),
            harness,
            server: "unix:///private/rex.sock".into(),
            block: "block:019f0000-0000-7000-8000-000000000001".into(),
            rex_session_id: "session:019f0000-0000-7000-8000-000000000002".into(),
            rex_instance_id: "019f0000-0000-4000-8000-000000000102".parse().unwrap(),
            harness_pid: 41,
            harness_started_at_ms: 1_234,
            program_name: "agy.123.old".into(),
            bound_at_ms: 5_678,
        };
        assert!(!saved.is_saved(pane.binding_id).await.unwrap());
        saved.save(&target, pane.clone()).await.unwrap();
        assert!(saved.is_saved(pane.binding_id).await.unwrap());
        assert_eq!(
            saved.load().await.unwrap().panes,
            [(target.clone(), pane.clone())]
        );
        saved.remove(&target, pane.binding_id).await.unwrap();
        assert!(saved.load().await.unwrap().panes.is_empty());
    }
    drop(sessions);
    assert!(
        lookup
            .is_admitted_interactive_session(&enrolled.address, RexInteractiveHarness::Codex)
            .await
            .is_err()
    );
    drop(store);
    assert!(saved.load().await.is_err());
    assert!(matches!(
        mac.system.close().await,
        switchboard_message_system::CloseReport::Closed
    ));
    central.close().await.unwrap();
}
