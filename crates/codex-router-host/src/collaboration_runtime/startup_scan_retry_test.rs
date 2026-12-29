#![forbid(unsafe_code)]

use super::{ProofFixture, ProviderRegistrationState, provider_session};
use collaboration_protocol::{ConversationCreateRequest, OperationId};
use router_clock::RuntimeClock;
use sqlx::Connection;
use std::time::Duration;

#[tokio::test]
async fn failed_startup_scan_withholds_until_retry_validates_and_recovers_launch() {
    use switchboard_session_store_contracts::{
        ProviderRegistrationCreator, ProviderRegistrationLaunch, ProviderRegistrationRead,
        StoredHarness, StoredSessionKind,
    };

    let fixture = Box::pin(ProofFixture::new()).await;
    let ProviderRegistrationState::Registered { attachment, .. } = fixture.state().await else {
        panic!("expected a registered session");
    };
    let mut launch = fixture.target.clone();
    launch.session_id = "pending-crash-recovery".to_owned().try_into().unwrap();
    let record = provider_session(
        fixture.database.parent().unwrap(),
        launch.clone(),
        &fixture.clock,
    );
    let facts = ProviderRegistrationLaunch {
        central_grant_origin: false,
        agent_program: StoredHarness::Claude,
        creator: ProviderRegistrationCreator::RouterOperator,
        session_kind: StoredSessionKind::Ordinary {},
    };
    let mut store = fixture.store.lock().await;
    store
        .record_provider_launch(&record, &attachment, &facts)
        .await
        .unwrap();
    let changes = store.subscribe_commits();
    drop(store);
    let retry = pending_scan(&fixture).await;
    let id = &fixture.address.address().session_id;
    let mut store = fixture.store.lock().await;
    assert!(matches!(
        store.lookup_provider_registration(id).await.unwrap(),
        Some(ProviderRegistrationRead::Withheld(_))
    ));
    drop(store);
    retry.finish(&fixture).await;
    assert!(
        changes.has_changed().unwrap(),
        "the retry must commit the recovered launch"
    );
    let mut store = fixture.store.lock().await;
    assert!(matches!(
        store.lookup_provider_registration(id).await.unwrap(),
        Some(ProviderRegistrationRead::Readable(_))
    ));
    assert!(matches!(
        store.provider_registration_state(&launch).await.unwrap(),
        Some(ProviderRegistrationState::Registered { .. })
    ));
    drop(store);
    fixture.ready().await;
    fixture.close().await;
}

const SWEEP: Duration = Duration::from_secs(30);

struct PendingScan {
    status: tokio::sync::watch::Sender<switchboard_message_system::MessageSystemObservation>,
    wait_id: usize,
}

async fn pending_scan(fixture: &ProofFixture) -> PendingScan {
    let mut db = fixture.connection().await;
    sqlx::query("ALTER TABLE provider_session_records RENAME TO held_records")
        .execute(&mut db)
        .await
        .unwrap();

    // Keep the actual enrolled link, but isolate the status signal so only the clock
    // can wake this pending scan while the table is being restored.
    let (status, receiver) = tokio::sync::watch::channel(*fixture.mac.system.status().borrow());
    let checkpoint = fixture.clock.wait_checkpoint();
    let scan = fixture
        .registrar
        .start_reconciliation(
            receiver,
            fixture.stop.clone(),
            &fixture.tasks,
            |error| panic!("snapshot retry failed after restoring the table: {error:?}"),
            |_| async {},
        )
        .await;
    assert!(
        scan.is_err(),
        "the Host must be warned about the failed first scan"
    );
    assert!(
        !fixture.tasks.is_empty(),
        "the watcher must survive the first scan"
    );
    let deadline = fixture.clock.monotonic_now().after(SWEEP);
    fixture.clock.not_due_check_now(deadline).await;
    let wait = fixture
        .clock
        .wait_registrations_since(checkpoint)
        .into_iter()
        .find(|wait| wait.deadline == deadline && wait.first_polled_at.is_some() && !wait.dropped)
        .expect("watcher armed its first retry");
    sqlx::query("ALTER TABLE held_records RENAME TO provider_session_records")
        .execute(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();
    PendingScan {
        status,
        wait_id: wait.id,
    }
}

impl PendingScan {
    async fn finish(self, fixture: &ProofFixture) {
        fixture.clock.advance(SWEEP).unwrap();
        fixture.clock.wait_until_dropped(self.wait_id).await;
        // Closing the status stream after the sweep wakes lets the watcher exit on its
        // next select, even when the retry produced no commit or readable binding.
        drop(self.status);
        fixture.tasks.close();
        fixture.tasks.wait().await;
    }
}

#[tokio::test]
async fn delayed_startup_scan_never_recovers_a_live_launch_before_initial_registration() {
    use switchboard_session_registration::{OperatorWorkspaceSelection, ProviderStartAuthority};
    use tokio::sync::oneshot::error::TryRecvError;

    let fixture = Box::pin(ProofFixture::new()).await;
    let ProviderRegistrationState::Registered { attachment, .. } = fixture.state().await else {
        panic!("expected the existing registered session");
    };
    let (initial_entered, initial_release) =
        fixture.registrar.hold_before_initial_register_for_test();
    let (mut recovery_entered, _recovery_release) =
        fixture.registrar.hold_before_recovery_register_for_test();
    let retry = pending_scan(&fixture).await;
    let mut live_target = fixture.target.clone();
    live_target.session_id = "live-during-startup".to_owned().try_into().unwrap();
    let record = provider_session(
        fixture.database.parent().unwrap(),
        live_target.clone(),
        &fixture.clock,
    );
    let request = ConversationCreateRequest {
        session_kind: None,
        operation_id: OperationId::try_from("019f0000-0000-7000-8000-00000000ce11".to_owned())
            .unwrap(),
        endpoint: live_target.endpoint.clone(),
        generation: None,
        working_directory: record.working_directory.clone(),
        created_by: record.created_by.clone(),
        approver: record.approver.clone(),
        requested_policy: record.requested_policy.clone(),
        settings: Some(collaboration_protocol::ProviderRequestedSettings {
            mode: Some("plan".to_owned()),
            ..Default::default()
        }),
        work_roots: Vec::new(),
        target_machine_id: None,
        full_access_approval_id: None,
    };
    let admitted = fixture
        .registrar
        .admit_fixture_start(
            request,
            ProviderStartAuthority::Operator {
                workspace: OperatorWorkspaceSelection::Named(attachment.workspace_id),
            },
        )
        .unwrap_or_else(|error| panic!("{}", error.message()));
    let (_, prepared) = fixture
        .registrar
        .prepare_start(admitted)
        .await
        .unwrap_or_else(|error| panic!("{}", error.message()));
    let opening = prepared.with_record(move |_, _| record);
    let target = live_target.clone();
    let launch_stop = fixture.stop.child_token();
    let launch = tokio::spawn(async move { opening.register_opening(target, &launch_stop).await });
    initial_entered.await.unwrap();
    assert!(matches!(
        fixture
            .store
            .lock()
            .await
            .provider_registration_state(&live_target)
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Launched { .. })
    ));

    tokio::select! {
        biased;
        result = &mut recovery_entered => {
            result.unwrap();
            panic!("delayed startup scan sent the live launch to CrashRecovery");
        }
        () = retry.finish(&fixture) => {}
    }
    assert_eq!(recovery_entered.try_recv(), Err(TryRecvError::Empty));
    assert!(
        fixture
            .store
            .lock()
            .await
            .session_record(&fixture.target)
            .await
            .unwrap()
            .is_some()
    );
    fixture.ready().await;

    initial_release.send(()).unwrap();
    launch
        .await
        .unwrap()
        .unwrap_or_else(|error| panic!("{}", error.message()));
    assert!(matches!(
        fixture
            .store
            .lock()
            .await
            .provider_registration_state(&live_target)
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Registered { .. })
    ));
    assert_eq!(recovery_entered.try_recv(), Err(TryRecvError::Empty));
    fixture.close().await;
}
