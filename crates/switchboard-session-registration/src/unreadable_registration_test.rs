//! Restart and sweep a mixed inventory on a live registered call lane.
use super::{ReconciliationRun, assert_parent_binding};
use crate::{
    ProviderSessionRegistration,
    registration_fixture::{CHILD_ID, PARENT_ID, RegistrationFixture, parent, session_ref},
};
use central_link_protocol::{CentralCall, CentralCallReply};
use fleet_identity_protocol::EndedSessionsPage;
use fleet_rpc::Envelope;
use router_clock::RuntimeClock as _;
use sqlx::Connection as _;
use switchboard_message_system::{
    MessageSystemObservation, MessageSystemReason, MessageSystemStatus,
};
use switchboard_session_read_service::ReadSessionDirectory as _;
use switchboard_session_store::ProviderOperationStoreError;
use switchboard_session_store_contracts::{
    ProviderRegistrationCreator, ProviderRegistrationState, ProviderSessionBinding,
    ProviderSessionEnding, StoredSessionKind,
};

const DAMAGED: &str = "damaged-registration";
const INTERVAL: std::time::Duration = super::super::super::RECONCILE_INTERVAL;

async fn change_binding(fixture: &RegistrationFixture, agent: &str, central: Option<&str>) {
    let mut db = fixture.provider_connection().await;
    let changed = sqlx::query(
        "UPDATE provider_session_records SET central_session_id=? WHERE target_session_id=?",
    )
    .bind(central)
    .bind(agent)
    .execute(&mut db)
    .await
    .unwrap();
    assert_eq!(changed.rows_affected(), 1);
    db.close().await.unwrap();
}

async fn reopen_mixed(fixture: &RegistrationFixture) -> ProviderSessionRegistration {
    {
        let registrar = fixture.open_registrar().await;
        fixture.record_registered_parent(&registrar).await;
        fixture
            .save_parent_credential(&registrar, None, "claude-local", false)
            .await;
        let other = session_ref(DAMAGED);
        fixture
            .record_launch(
                &registrar,
                &other,
                ProviderRegistrationCreator::RouterOperator,
                StoredSessionKind::Ordinary {},
            )
            .await;
        registrar
            .store
            .lock()
            .await
            .save_provider_registration(
                &other,
                &fixture.attachment,
                &ProviderSessionBinding::new(CHILD_ID.parse().unwrap()),
                registrar.now_ms(),
            )
            .await
            .unwrap();
        fixture
            .save_fixture_credential(&registrar, (DAMAGED, CHILD_ID), None, "claude-local", false)
            .await;
        assert_eq!(
            registrar
                .store
                .lock()
                .await
                .list_sessions(&other.endpoint)
                .await
                .unwrap()
                .len(),
            2
        );
    }
    change_binding(fixture, DAMAGED, None).await;
    fixture.open_registrar().await
}

// A sweep finishes only after its catch-up RPC and the next clock wait.
// Pump the test lane while the spawned watcher owns that RPC.
async fn completed_sweep(fixture: &RegistrationFixture) {
    let deadline = fixture.clock.monotonic_now().after(INTERVAL);
    fixture
        .drive(
            async {
                while !fixture.clock.has_not_due_check_now(deadline) {
                    tokio::task::yield_now().await;
                }
            },
            |call| {
                if let CentralCall::ListClosedMachineSessions(request) = call {
                    return CentralCallReply::ListClosedMachineSessions(Envelope {
                        target: request.target.clone(),
                        body: fleet_identity_protocol::ClosedMachineSessionsPage {
                            sessions: vec![],
                            next: None,
                        },
                    });
                }
                let CentralCall::EndedSessionsSince(request) = call else {
                    panic!("startup must not issue an End or Register for either row")
                };
                CentralCallReply::EndedSessionsSince(Envelope {
                    target: request.target.clone(),
                    body: EndedSessionsPage {
                        sessions: Vec::new(),
                        next: None,
                    },
                })
            },
        )
        .await;
}

fn capture(path: &std::path::Path) -> tracing::subscriber::DefaultGuard {
    tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_max_level(tracing::Level::ERROR)
            .with_writer(std::fs::File::create(path).unwrap())
            .finish(),
    )
}

async fn storage_id(fixture: &RegistrationFixture, session: &str) -> String {
    let mut db = fixture.provider_connection().await;
    let id: i64 =
        sqlx::query_scalar("SELECT rowid FROM provider_session_records WHERE target_session_id=?")
            .bind(session)
            .fetch_one(&mut db)
            .await
            .unwrap();
    db.close().await.unwrap();
    id.to_string()
}

fn assert_report(line: &str, mut ids: Vec<&str>) {
    ids.sort_unstable();
    let reason = if ids.is_empty() {
        "recovered"
    } else {
        "invalid_registration"
    };
    assert!(line.contains("provider_session_records"));
    assert!(line.contains(&format!("row_ids={ids:?}")));
    assert!(line.contains(reason));
    assert!(!line.contains(DAMAGED) && !line.contains("lead") && !line.contains("claude-local"));
}

fn reports(path: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|line| line.contains("unreadable provider registrations"))
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn restart_serves_only_the_valid_binding_and_retires_only_its_credential() {
    let fixture = RegistrationFixture::new().await;
    let registrar = reopen_mixed(&fixture).await;
    let root = tempfile::tempdir().unwrap();
    let log = root.path().join("registration.log");
    let _capture = capture(&log);
    let run = ReconciliationRun::new();
    run.start(&registrar).await.unwrap();
    completed_sweep(&fixture).await;
    let directory = registrar.saved_read_directory_for_test();
    assert_parent_binding(&directory, &fixture, true).await;
    let listed = registrar
        .store
        .lock()
        .await
        .list_sessions(&parent().endpoint)
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].target, parent());
    assert!(directory.locate(&"lead".parse().unwrap()).await.is_some());
    assert!(directory.locate(&DAMAGED.parse().unwrap()).await.is_none());
    assert!(matches!(
        registrar
            .store
            .lock()
            .await
            .session_record(&session_ref(DAMAGED))
            .await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));

    let mut commits = registrar.store.lock().await.subscribe_commits();
    fixture.end_enrollment();
    run.observation.send_replace(MessageSystemObservation {
        status: MessageSystemStatus::EnrollmentEnded,
        reason: MessageSystemReason::NoReason,
    });
    commits.changed().await.unwrap();
    run.stop().await;
    let mut store = registrar.store.lock().await;
    assert!(
        matches!(store.provider_registration_state(&parent()).await.unwrap(),
        Some(ProviderRegistrationState::Ended { ending: ProviderSessionEnding::EnrollmentEnded { central_session_id }, .. })
            if central_session_id.as_str() == PARENT_ID)
    );
    assert!(matches!(
        store
            .provider_registration_state(&session_ref(DAMAGED))
            .await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    drop(store);
    let mut credentials = registrar.credentials.lock().await;
    assert!(
        credentials
            .lookup_session_credential_by_central_id(&PARENT_ID.parse().unwrap())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        credentials
            .lookup_session_credential_by_central_id(&CHILD_ID.parse().unwrap())
            .await
            .unwrap()
            .is_some()
    );
    let messages = reports(&log);
    assert_eq!(messages.len(), 1);
    assert_report(&messages[0], vec![&storage_id(&fixture, DAMAGED).await]);
}

#[tokio::test]
async fn sweeps_report_changes_to_the_bad_id_set_and_one_recovery() {
    let fixture = RegistrationFixture::new().await;
    let registrar = reopen_mixed(&fixture).await;
    let root = tempfile::tempdir().unwrap();
    let log = root.path().join("sweeps.log");
    let _capture = capture(&log);
    let run = ReconciliationRun::new();
    run.start(&registrar).await.unwrap();
    completed_sweep(&fixture).await;
    for _ in 0..2 {
        fixture.clock.advance(INTERVAL).unwrap();
        completed_sweep(&fixture).await;
    }
    let first = reports(&log);
    assert_eq!(first.len(), 1);
    let damaged = storage_id(&fixture, DAMAGED).await;
    let parent = storage_id(&fixture, "lead").await;
    assert_report(&first[0], vec![&damaged]);
    for (agent, id) in [
        ("lead", None),
        (DAMAGED, Some(CHILD_ID)),
        ("lead", Some(PARENT_ID)),
        ("lead", Some(PARENT_ID)),
    ] {
        change_binding(&fixture, agent, id).await;
        fixture.clock.advance(INTERVAL).unwrap();
        completed_sweep(&fixture).await;
    }
    run.stop().await;
    let lines = reports(&log);
    assert_eq!(lines.len(), 4);
    assert_report(&lines[1], vec![&damaged, &parent]);
    assert_report(&lines[2], vec![&parent]);
    assert_report(&lines[3], vec![]);
}
