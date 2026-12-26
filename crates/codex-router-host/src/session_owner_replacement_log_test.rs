//! Supervised task exits must report the stopped publisher's own outstanding work.
use super::*;
use crate::session_owner_preparation_fixture::ControllerPanic;
use std::time::Duration;
use tracing_subscriber::layer::SubscriberExt;

const LOST_TASK: &str = "session task lost without a replacement";

#[tokio::test(flavor = "current_thread")]
async fn two_crashes_replace_the_owner_before_the_next_delivery_and_save_the_turn() {
    within_steps(
        2_000_000,
        "inbox worker then owner",
        recover_after_worker_loss(),
    )
    .await;
}

async fn recover_after_worker_loss() {
    let fixture = StoreFixture::new(Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let target = fixture.record_session(SCRIPTED_SESSION).await;
    let board = ProviderIdentity::session_to_board(&target).unwrap();
    let key = switchboard_session_events::session_log_key(&board);
    let (log, gate) = writer_gate::open_gated_writer(&fixture).await;
    let mut setup = prepare_recorded_session(
        fixture,
        target,
        &log,
        ScriptControls {
            work: ScriptedWork::HoldPromptReply,
            ..Default::default()
        },
    );
    // Take the actual worker before opening the door so we can end it independently.
    let (inbox, worker) = setup.hub.owner_inbox(board, NonZeroUsize::MIN);
    let reader = tokio::spawn(worker.unwrap().run(CancellationToken::new()));
    let old = setup
        .door
        .open(setup.target.clone(), Default::default())
        .unwrap();
    setup.restore(&old).await;
    setup
        .observe(|event| matches!(event, ScriptObservation::LiveReported))
        .await;
    let _live = attach_after_load(&setup).await;
    let previous = old.snapshots().borrow().owner;
    assert!(inbox.is_incarnation_current(previous.incarnation.0));
    reader.abort();
    assert!(reader.await.unwrap_err().is_cancelled());
    assert_eq!(
        inbox.applied_state(previous.incarnation.0),
        switchboard_session_events::owner_inbox::InboxAppliedState::Closed
    );

    let (sender, mut lines) = mpsc::unbounded_channel();
    let _subscriber =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(RecordEvents(sender)));
    old.abort_registered_task_for_test();
    let bound = setup
        .observe(|event| matches!(event, ScriptObservation::Bound(_)))
        .await;
    let successor = setup.owner();
    let next = successor.snapshots().borrow().owner;
    assert_ne!(
        next.incarnation, previous.incarnation,
        "the door still points to the dead owner"
    );
    assert_eq!(bound, ScriptObservation::Bound(next));
    let (level, line) = lines
        .try_recv()
        .expect("replacement reported before delivery");
    assert_eq!(level, tracing::Level::WARN);
    assert!(
        line.contains("session task replaced")
            && line.contains(&format!("session_id={SCRIPTED_SESSION:?} "))
            && line.contains("reason=\"cancelled\" "),
        "{line}"
    );

    let restored = successor
        .restore_for_delivery(Uuid::now_v7())
        .await
        .unwrap();
    assert!(
        matches!(restored.reply, SessionOwnerReply::RestoreFinished(result)
        if matches!(result.disposition, RestoreDisposition::Restored { .. }))
    );
    setup
        .observe(|event| matches!(event, ScriptObservation::LiveReported))
        .await;
    let (input, caller) = setup.start_watcher_turn(&successor).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    let taken = setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await;
    assert!(matches!(taken, ScriptObservation::PromptTaken(auth)
        if auth.incarnation == next.incarnation && auth.input_id == input.input));
    setup
        .script
        .run_events(next.incarnation)
        .unwrap()
        .send(answer_item(&input, 0))
        .await
        .unwrap();
    mailbox_barrier(&successor, &input).await;
    setup.script.finish_prompt(next.incarnation).unwrap();
    script::assert_prompt_end(&input, caller.terminal.await.unwrap());
    setup.door.shutdown().await;
    gate.finish().await;
    let cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
    assert_saved_turn(&cut, &input, 1);
    assert_eq!(successor.save_status_for_test(), Default::default());
    assert!(lines.try_recv().is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn two_crashes_refused_replacement_reports_the_failed_task_once() {
    within_steps(
        2_000_000,
        "registered owner refusal",
        refused_replacement(false),
    )
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn two_crashes_refused_replacement_after_create_reports_the_failed_task_once() {
    within_steps(
        2_000_000,
        "adopted owner refusal",
        refused_replacement(true),
    )
    .await;
}

async fn refused_replacement(created: bool) {
    let controls = ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    };
    let mut setup = if created {
        let mut setup = ScriptedSession::with_saved_session(controls).await;
        let operation = OperationId::generate();
        setup
            .fixture
            .store
            .lock()
            .await
            .admit(ProviderOperationAdmission {
                operation_id: operation.clone(),
                operation_kind: ProviderOperationKind::ConversationCreate,
                binding: ConversationBindingIdentity::ExternalProvider {
                    binding: setup.fixture.binding.clone(),
                },
                admitted_at_ms: 0,
            })
            .await
            .unwrap();
        let opened = setup
            .door
            .create_with_harness(
                setup.target.endpoint.clone(),
                operation,
                provider_session_machines::harness_lifecycle::OpenSetup {
                    cwd: setup.fixture.path.parent().unwrap().to_owned(),
                    work_roots: Default::default(),
                    workspace_plugin_paths: Vec::new(),
                    scratch_folder: None,
                    mcp_session_auth: None,
                },
                Default::default(),
                Default::default(),
            )
            .await;
        assert!(matches!(opened, Ok(report) if report.session.0 == SCRIPTED_SESSION));
        setup
            .observe(|event| matches!(event, ScriptObservation::LiveReported))
            .await;
        setup
    } else {
        ScriptedSession::load_saved(controls).await
    };
    let owner = setup.owner();
    let (input, caller) = setup.start_watcher_turn(&owner).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await;
    mailbox_barrier(&owner, &input).await;
    wait_for_settled_publications(&owner).await;
    let (sender, mut lines) = mpsc::unbounded_channel();
    let _subscriber =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(RecordEvents(sender)));
    setup.preparation.refuse_next_replacement();
    force_owner_failure(&owner, input.generation).await;
    assert!(
        caller.terminal.await.is_err(),
        "the failed owner's guard releases its caller"
    );
    assert!(!setup.preparation.take_replacement_refusal());
    assert!(Arc::ptr_eq(&owner, &setup.owner()));
    let (level, line) = lines.try_recv().expect("missing unreplaced task warning");
    assert_eq!(level, tracing::Level::WARN);
    assert!(
        line.contains(LOST_TASK)
            && line.contains(&format!("session_id={SCRIPTED_SESSION:?} "))
            && line.contains("reason=\"executorStopped\" ")
            && line.contains("turn_running=true ")
            && line.contains("waiting_publications=0 ")
            && line.contains("oldest_unsaved_ms=0 "),
        "{line}"
    );
    setup.door.shutdown().await;
    assert!(lines.try_recv().is_err(), "one warning for the failed task");
}

#[tokio::test(flavor = "current_thread")]
async fn two_crashes_recovery_suppressed_by_stop_has_no_task_loss_warning() {
    within_steps(2_000_000, "shutdown before recovery", async {
        let setup = ScriptedSession::load_saved(ScriptControls::default()).await;
        let owner = setup.owner();
        wait_for_settled_publications(&owner).await;
        let (sender, mut lines) = mpsc::unbounded_channel();
        let _subscriber = tracing::subscriber::set_default(
            tracing_subscriber::registry().with(RecordEvents(sender)),
        );
        let (entered, release) = setup.preparation.pause_before_recovery();
        owner.abort_registered_task_for_test();
        entered.await.unwrap();
        let mut stop = Box::pin(setup.door.shutdown());
        assert!(futures_util::poll!(&mut stop).is_pending());
        assert!(setup.door.intake_ended_token_for_test().is_cancelled());
        release.send(()).unwrap();
        stop.await;
        assert!(Arc::ptr_eq(&owner, &setup.owner()));
        assert!(
            lines.try_recv().is_err(),
            "shutdown must not report a failed recovery"
        );
    })
    .await;
}

#[derive(Clone, Copy, Debug)]
enum Stop {
    Executor,
    Panic,
    Abort,
}

#[tokio::test(flavor = "current_thread")]
async fn each_replacement_reports_the_failed_tasks_publication_backlog() {
    for stop in [Stop::Executor, Stop::Panic, Stop::Abort] {
        for hold in [false, true] {
            within_steps(
                2_000_000,
                &format!("replacement {stop:?}, held={hold}"),
                observe_stop(stop, hold),
            )
            .await;
        }
    }
}

async fn observe_stop(stop: Stop, hold: bool) {
    let (sender, mut lines) = mpsc::unbounded_channel();
    let _subscriber =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(RecordEvents(sender)));
    let (mut setup, log, gate) = load_with_writer_gate(ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    })
    .await;
    let owner = setup.owner();
    let incarnation = owner.snapshots().borrow().owner.incarnation;
    let events = setup.script.run_events(incarnation).unwrap();
    let (input, caller) = setup.start_watcher_turn(&owner).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await;
    mailbox_barrier(&owner, &input).await;
    wait_for_settled_publications(&owner).await;
    let held = hold.then(|| gate.hold());
    if hold {
        events.send(answer_item(&input, 0)).await.unwrap();
        mailbox_barrier(&owner, &input).await;
        wait_for_writer_backlog(&log).await;
        setup
            .fixture
            .clock
            .advance(Duration::from_millis(1250))
            .unwrap();
        events.send(answer_item(&input, 1)).await.unwrap();
        mailbox_barrier(&owner, &input).await;
    }
    setup
        .fixture
        .clock
        .advance(Duration::from_millis(250))
        .unwrap();
    let reason = match stop {
        Stop::Executor => {
            force_owner_failure(&owner, input.generation).await;
            "executorStopped"
        }
        Stop::Panic => {
            setup.preparation.arm_panics(&[ControllerPanic::Cancel]);
            let result = owner.cancel_turn(input.generation, input.turn).await;
            assert!(matches!(result, Err(OwnerDoorError::OwnerStopped)));
            setup.preparation.assert_panics_consumed();
            "panicked"
        }
        Stop::Abort => {
            owner.abort_registered_task_for_test();
            "cancelled"
        }
    };
    let (level, fields) = within_steps(250_000, "replacement warning", lines.recv())
        .await
        .unwrap();
    assert_eq!(level, tracing::Level::WARN);
    assert!(fields.contains("session task replaced"), "{fields}");
    assert!(
        fields.contains(SCRIPTED_SESSION) && fields.contains(reason),
        "{fields}"
    );
    let (waiting, age) = if hold { (2, 1500) } else { (0, 0) };
    assert!(
        fields.contains(&format!("waiting_publications={waiting} ")),
        "{fields}"
    );
    assert!(
        fields.contains(&format!("oldest_unsaved_ms={age} ")),
        "{fields}"
    );
    assert_ne!(
        setup.owner().snapshots().borrow().owner.incarnation,
        incarnation
    );
    drop(held);
    let _settlement = caller.terminal.await.unwrap();
    setup.door.shutdown().await;
    gate.finish().await;
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let key = switchboard_session_events::session_log_key(&board);
    let cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
    assert_saved_items(&cut, &input, waiting);
    assert_eq!(
        cut.events
            .iter()
            .filter(|event| matches!(
                event.record.payload,
                SessionLogEventPayload::ItemFinished { .. }
            ))
            .count(),
        waiting
    );
    assert_eq!(setup.owner().save_status_for_test().lost, 0);
    assert!(lines.try_recv().is_err());
}
