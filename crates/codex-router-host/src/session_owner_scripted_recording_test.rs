//! V25, Host half: while the session log is behind, the real owner's serialized Prompt arm
//! refuses a new turn before the harness is offered it; the running turn still finishes and
//! the existing local stop (`cancel_turn` → `begin_cancel` → `send_cancel`) is never held.
//! Once the file can be written again the writer's own probe clears the fault, and the very
//! next Prompt is admitted with no other save (R48, D41; D46 is M4's).

use super::*;
use provider_session_machines::session_owner::AuthorizationTarget;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_session_events::{
    RecordingBehindReason, RecordingHealth, SessionLogCommitFailure, SessionLogWriter,
};
use switchboard_session_log::{SessionLogEventPayload, SessionLogKey, SessionLogSessionInput};

fn probe_session() -> SessionLogSessionInput {
    SessionLogSessionInput {
        session_key: SessionLogKey::new("v25-probe"),
        agent_kind: None,
        agent_session_id: None,
    }
}

/// One save through the shared writer; its result is what recording health follows.
async fn probe_save(log: &SessionLogWriter, turn: &str) -> Result<(), SessionLogCommitFailure> {
    let probe = probe_session();
    log.commit_events(
        probe.session_key.clone(),
        Some(probe),
        vec![log.new_event(SessionLogEventPayload::TurnStarted {
            turn_id: turn.parse().expect("turn id"),
        })],
    )
    .await
    .map(|_| ())
}

async fn load_with_session_log(
    controls: ScriptControls,
) -> (ScriptedSession, Arc<SessionLogWriter>, std::path::PathBuf) {
    let fixture = StoreFixture::new(std::sync::Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let target = fixture.record_session(SCRIPTED_SESSION).await;
    let log_path = fixture
        .path
        .with_file_name(switchboard_session_events::SESSION_LOG_FILE_NAME);
    let log = SessionLogWriter::open_running_for_test(&log_path, fixture.clock.clone())
        .await
        .expect("session log");
    let hub = Arc::new(
        ProviderSessionEventHub::new(
            fixture.clock.clone(),
            crate::provider_test_support::registration_scope(fixture.store.clone()),
        )
        .with_session_log(Arc::clone(&log)),
    );
    let mut harness = None;
    let preparation =
        Arc::new(crate::session_owner_preparation_fixture::PreparationFixture::default());
    let door = Arc::new(SessionOwnerDoor::new(
        None,
        |tasks| {
            let (script, observations) =
                ScriptedHarness::with_controls(tasks, ReplayCapture::Complete, controls);
            harness = Some((script.clone(), observations));
            script
        },
        fixture.clock.clone(),
        std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
            fixture.store.clone(),
        )),
        hub.clone(),
        CancellationToken::new(),
        preparation.clone(),
    ));
    let (script, observations) = harness.expect("the production door constructed its harness");
    let mut setup = ScriptedSession {
        fixture,
        door,
        script,
        observations,
        target,
        hub,
        preparation,
    };
    let owner = setup
        .door
        .open(setup.target.clone(), Default::default())
        .expect("bind the saved session through the production door");
    setup.restore(&owner).await;
    setup
        .observe(|event| matches!(event, ScriptObservation::LiveReported))
        .await;
    (setup, log, log_path)
}

async fn wait_turn_not_running(owner: &SessionOwnerAddress) {
    let mut snapshots = owner.snapshots();
    while matches!(snapshots.borrow().turn, SessionTurn::Running { .. }) {
        snapshots.changed().await.expect("owner snapshots");
    }
}

/// A fixed UUIDv7 turn id, never read from the wall clock.
fn fixed_turn(seconds: u64) -> TurnId {
    TurnId(Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        1_765_000_000 + seconds,
        0,
    )))
}

fn prompt(input: &OwnerInput) -> SessionOwnerCommand {
    SessionOwnerCommand::Prompt {
        input: input.clone(),
        admission: PromptAdmission::Direct,
    }
}

#[tokio::test]
async fn v25_store_faults_a_behind_log_refuses_new_turns_before_the_harness_and_never_holds_the_stop()
 {
    let (mut setup, log, log_path) = load_with_session_log(ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    })
    .await;
    let owner = setup.owner();
    let incarnation = owner.snapshots().borrow().owner.incarnation;
    let board = ProviderIdentity::session_to_board(&setup.target).expect("board session");
    let session_key = switchboard_session_events::session_log_key(&board);

    // 1. A turn is running.
    let running = setup.input(&owner, fixed_turn(1)).await;
    let running_caller = start_delivery(&owner, running.clone(), prompt(&running)).await;
    assert_eq!(
        running_caller.accepted.await.expect("running prompt"),
        InputAcceptance::Started
    );
    setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await;

    // 2. Another connection holds the log's lock: saves fail and recording falls behind.
    let mut holder = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&log_path)
            // Waits out the writer's own save of the running turn, then holds the lock.
            .busy_timeout(std::time::Duration::from_secs(10)),
    )
    .await
    .expect("second connection");
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut holder)
        .await
        .expect("lock the log");
    let failed_save = probe_save(&log, "probe-1").await;
    assert_eq!(
        failed_save,
        Err(SessionLogCommitFailure::NotSaved(
            RecordingBehindReason::Busy
        ))
    );
    assert_eq!(
        log.recording_health(&session_key),
        RecordingHealth::Behind(RecordingBehindReason::Busy)
    );

    // 3. The local stop of the running turn reaches the harness while recording is behind.
    let _stop = owner
        .cancel_turn(running.generation, running.turn)
        .await
        .expect("the local stop is admitted while recording is behind");
    let ScriptObservation::CancelBegun(begun) = setup
        .observe(|event| matches!(event, ScriptObservation::CancelBegun(_)))
        .await
    else {
        panic!("begin_cancel was not reached")
    };
    let ScriptObservation::CancelSent(sent) = setup
        .observe(|event| matches!(event, ScriptObservation::CancelSent(_)))
        .await
    else {
        panic!("send_cancel was not reached")
    };
    assert_eq!(
        begun.target,
        AuthorizationTarget::ExistingTurn { turn: running.turn }
    );
    assert_eq!(sent, begun);
    assert!(log.recording_health(&session_key).is_behind());

    // 4. The running turn finishes; a new Prompt is refused before any offer reaches the harness.
    setup
        .script
        .finish_prompt(incarnation)
        .expect("the running prompt's reply");
    let _running_terminal = running_caller.terminal.await.expect("running terminal");
    wait_turn_not_running(&owner).await;
    let refused = setup.input(&owner, fixed_turn(2)).await;
    let refused_caller = start_delivery(&owner, refused.clone(), prompt(&refused)).await;
    let refused_acceptance = refused_caller.accepted.await.expect("refused acceptance");
    assert!(log.recording_health(&session_key).is_behind());
    assert_ne!(refused_acceptance, InputAcceptance::Started);
    while let Ok(event) = setup.observations.try_recv() {
        assert!(
            !matches!(
                &event,
                ScriptObservation::PromptOffered(authorization)
                    | ScriptObservation::PromptTaken(authorization)
                    if authorization.input_id == refused.input
            ),
            "a new turn reached the harness while recording was behind: {event:?}"
        );
    }

    // 5. The fault clears with no synthetic save: only the one injected clock moves, and the
    //    very next real Prompt is admitted. (The owner's own batches queued while the file was
    //    locked may land first; the writer's probe alone is decided in v25_writer_faults.)
    sqlx::query("ROLLBACK")
        .execute(&mut holder)
        .await
        .expect("unlock the log");
    let mut recovered = log.recording_health(&session_key);
    let right_after_unlock = recovered;
    let mut advances = 0;
    for _ in 0..200 {
        if recovered == RecordingHealth::Current {
            break;
        }
        advances += 1;
        setup
            .fixture
            .clock
            .advance(switchboard_session_events::BUSY_RECOVERY_PROBE_INTERVAL)
            .expect("advance the injected clock");
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        // Synchronize with sqlx's worker thread (an in-flight `force_group` or
        // `probe_busy_store` holding `writer.store`) via a read-only head query; writes nothing.
        let _ = log.head(&session_key).await.expect("read-only head sync");
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        recovered = log.recording_health(&session_key);
    }
    assert_eq!(
        right_after_unlock,
        RecordingHealth::Behind(RecordingBehindReason::Busy)
    );
    assert_eq!(
        recovered,
        RecordingHealth::Current,
        "recording recovered with no synthetic save, after {advances} probe intervals"
    );
    assert_eq!(
        log.head(&probe_session().session_key)
            .await
            .expect("head")
            .map(|head| head.newest_event_number),
        None,
        "no save of any other session was needed: the only one was refused while locked"
    );
    let admitted = setup.input(&owner, fixed_turn(3)).await;
    let admitted_caller = start_delivery(&owner, admitted.clone(), prompt(&admitted)).await;
    assert_eq!(
        admitted_caller.accepted.await.expect("admitted prompt"),
        InputAcceptance::Started
    );
    let ScriptObservation::PromptTaken(taken) = setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await
    else {
        panic!("the admitted prompt was not taken")
    };
    assert_eq!(taken.input_id, admitted.input);
    setup.script.finish_prompt(incarnation);
    setup.door.shutdown().await;
}
