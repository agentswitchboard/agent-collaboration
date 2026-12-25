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

pub(super) async fn load_with_session_log(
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
    let setup = start_recorded_session(fixture, target, &log, controls).await;
    (setup, log, log_path)
}

async fn start_recorded_session(
    fixture: StoreFixture<router_clock::ManualClock>,
    target: SessionRef,
    log: &Arc<SessionLogWriter>,
    controls: ScriptControls,
) -> ScriptedSession {
    let mut setup = prepare_recorded_session(fixture, target, log, controls);
    let owner = setup
        .door
        .open(setup.target.clone(), Default::default())
        .expect("bind the saved session through the production door");
    setup.restore(&owner).await;
    setup
        .observe(|event| matches!(event, ScriptObservation::LiveReported))
        .await;
    setup
}

fn prepare_recorded_session(
    fixture: StoreFixture<router_clock::ManualClock>,
    target: SessionRef,
    log: &Arc<SessionLogWriter>,
    controls: ScriptControls,
) -> ScriptedSession {
    let RecordingDoor {
        door,
        script,
        observations,
        hub,
        preparation,
    } = recording_door(&fixture.store, &fixture.clock, log, controls);
    ScriptedSession {
        fixture,
        door,
        script,
        observations,
        target,
        hub,
        preparation,
    }
}

struct RecordingDoor {
    door: Arc<SessionOwnerDoor>,
    script: Arc<ScriptedHarness>,
    observations: mpsc::UnboundedReceiver<ScriptObservation>,
    hub: Arc<ProviderSessionEventHub>,
    preparation: Arc<crate::session_owner_preparation_fixture::PreparationFixture>,
}

fn recording_door(
    store: &Arc<tokio::sync::Mutex<ProviderOperationStore>>,
    clock: &Arc<router_clock::ManualClock>,
    log: &Arc<SessionLogWriter>,
    controls: ScriptControls,
) -> RecordingDoor {
    // Nested waits and the outer scenario share this writer, including after restart.
    let _outside_step_limit = STEP_WRITER.try_with(|state| {
        state.borrow_mut().log = Arc::downgrade(log);
    });
    let hub = Arc::new(
        ProviderSessionEventHub::new(
            clock.clone(),
            crate::provider_test_support::registration_scope(store.clone()),
        )
        .with_session_log(Arc::clone(log)),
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
        clock.clone(),
        std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
            store.clone(),
        )),
        hub.clone(),
        CancellationToken::new(),
        preparation.clone(),
    ));
    let (script, observations) = harness.expect("the production door constructed its harness");
    RecordingDoor {
        door,
        script,
        observations,
        hub,
        preparation,
    }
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

#[derive(Default)]
struct StepWriter {
    log: std::sync::Weak<SessionLogWriter>,
    deliberate_hold: std::sync::Weak<()>,
}

tokio::task_local! {
    static STEP_WRITER: std::cell::RefCell<StepWriter>;
}

// A fixture holding the writer or history must still detect a stuck owner.
// A reservation exists even when the gate prevents the writer doing any I/O.
fn held_by_test<T>(resource: T) -> (T, Arc<()>) {
    let hold = STEP_WRITER.with(|state| {
        let mut state = state.borrow_mut();
        let hold = state.deliberate_hold.upgrade().unwrap_or_default();
        state.deliberate_hold = Arc::downgrade(&hold);
        hold
    });
    (resource, hold)
}

fn count_scheduler_step() -> bool {
    STEP_WRITER.with(|state| {
        let state = state.borrow();
        state.deliberate_hold.strong_count() != 0
            || state.log.upgrade().is_none_or(|log| log.is_idle())
    })
}

// Each scenario has one writer shared by all its sessions. Its nested limits
// must also stop counting scheduler turns while the real writer is busy.
pub(super) async fn within_steps<T>(
    steps: usize,
    stage: &str,
    work: impl std::future::Future<Output = T>,
) -> T {
    let bounded = async {
        tokio::select! {
          biased;
          result = work => result,
          () = async {
              let mut remaining = steps;
              while remaining != 0 {
                  tokio::task::yield_now().await;
                  if count_scheduler_step() {
                      remaining -= 1;
                  }
              }
          } => {
              eprintln!("scheduler step limit {steps} reached: {stage}");
              panic!("no result within {steps} scheduler steps: {stage}");
          },
        }
    };
    if STEP_WRITER.try_with(|_| ()).is_ok() {
        bounded.await
    } else {
        STEP_WRITER.scope(Default::default(), bounded).await
    }
}

#[tokio::test]
async fn held_saves_keep_the_owner_and_all_turn_facts_in_order() {
    within_steps(
        2_000_000,
        "held turn TurnSchedule::Burst",
        finish_during_held_saves(TurnSchedule::Burst),
    )
    .await;
}

#[tokio::test]
async fn held_saves_do_not_delay_cancel_confirmation_past_its_deadline() {
    within_steps(
        2_000_000,
        "held turn TurnSchedule::CancelBurst",
        finish_during_held_saves(TurnSchedule::CancelBurst),
    )
    .await;
}

#[tokio::test]
async fn held_saves_keep_the_paced_reader_ahead_of_cancel_expiry() {
    within_steps(
        2_000_000,
        "held turn TurnSchedule::CancelPaced",
        finish_during_held_saves(TurnSchedule::CancelPaced),
    )
    .await;
}

enum TurnSchedule {
    Burst,
    CancelBurst,
    CancelPaced,
}

async fn mailbox_barrier(owner: &SessionOwnerAddress, input: &OwnerInput) {
    drain_owner_mailbox(owner, input.generation).await;
}

async fn drain_owner_mailbox(
    owner: &SessionOwnerAddress,
    generation: provider_session_machines::SessionGeneration,
) {
    assert!(matches!(
        owner
            .admit(SessionOwnerCommand::CancelTurn {
                generation,
                turn: fixed_turn(2),
            })
            .await,
        Err(OwnerDoorError::Refused { .. })
    ));
}

pub(super) struct RecordedReader {
    pub(super) attachment: collaboration_contracts::SessionEventAttachment,
    owner: Arc<SessionOwnerAddress>,
    seen: Vec<collaboration_contracts::HubEvent>,
}

impl RecordedReader {
    async fn next_event(&mut self) -> SessionEvent {
        match self.attachment.receiver.recv().await {
            Ok(event) => {
                self.seen.push(event.clone());
                event.event
            }
            Err(error) => {
                let status = self.owner.snapshots().borrow().publication;
                eprintln!(
                    "reader epoch={} ended: {error:?}, publication={status:?}, events={:?}",
                    self.attachment.epoch, self.seen
                );
                panic!(
                    "lost live reader: {error:?}, publication={status:?}, events={:?}",
                    self.seen
                );
            }
        }
    }
}

// LiveReported means the script enqueued its final observation. The first
// barrier drains those observations, the second drains the publication replies.
pub(super) async fn attach_after_load(setup: &ScriptedSession) -> RecordedReader {
    within_steps(500_000, "complete load replay before attaching", async {
        let owner = setup.owner();
        let SessionLifecycle::Live { generation } = owner.snapshots().borrow().lifecycle else {
            panic!("load did not reach Live");
        };
        drain_owner_mailbox(&owner, generation).await;
        wait_for_settled_publications(&owner).await;
        drain_owner_mailbox(&owner, generation).await;
        let loaded = owner.snapshots().borrow().clone();
        assert_eq!(loaded.lifecycle, SessionLifecycle::Live { generation });
        assert_eq!(loaded.publication, PublicationStatus::Current);
        let board = ProviderIdentity::session_to_board(&setup.target).expect("board session");
        let attachment = setup
            .hub
            .attach_loaded_live(&board)
            .await
            .expect("published load");
        assert!(
            attachment
                .snapshot
                .iter()
                .any(|entry| matches!(&entry.event,
            SessionEvent::ItemStarted { item } if item.text.as_deref() == Some(LIVE_TEXT))),
            "load did not publish its final live item"
        );
        RecordedReader {
            attachment,
            owner,
            seen: Vec::new(),
        }
    })
    .await
}

async fn finish_during_held_saves(schedule: TurnSchedule) {
    use futures_util::FutureExt;
    const ITEMS: usize = 96;
    let cancel = !matches!(schedule, TurnSchedule::Burst);
    let paced = matches!(schedule, TurnSchedule::CancelPaced);
    let (mut setup, log, gate) = load_with_writer_gate(ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    })
    .await;
    let owner = setup.owner();
    let incarnation = owner.snapshots().borrow().owner.incarnation;
    let events = setup
        .script
        .run_events(incarnation)
        .expect("live event port");
    let board = ProviderIdentity::session_to_board(&setup.target).expect("board session");
    let key = switchboard_session_events::session_log_key(&board);
    let mut live = attach_after_load(&setup).await;
    let input = setup.input(&owner, fixed_turn(1)).await;
    let caller = start_delivery(&owner, input.clone(), prompt(&input)).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await;
    while !matches!(live.next_event().await, SessionEvent::TurnStarted { .. }) {}
    let held = gate.hold();
    if cancel {
        owner
            .cancel_turn(input.generation, input.turn)
            .await
            .unwrap()
            .expect("cancel sent");
        setup
            .observe(|event| matches!(event, ScriptObservation::CancelSent(_)))
            .await;
        assert_eq!(
            owner.snapshots().borrow().turn,
            SessionTurn::Cancelling { turn: input.turn }
        );
    }

    let mut sent = 0;
    for index in 0..ITEMS {
        let mut send = events.send(answer_item(&input, index));
        // A stale command is a mailbox barrier. After the owner has drained the
        // preceding events, only a save-dependent wait could still block this one.
        if let Some(result) = send.as_mut().now_or_never() {
            result.expect("live stream");
        } else {
            mailbox_barrier(&owner, &input).await;
            if let Some(result) = send.as_mut().now_or_never() {
                result.expect("stream after processing preceding events");
            } else if paced {
                // The reader cannot deliver the terminal ahead of this pending event.
                setup
                    .fixture
                    .clock
                    .advance(std::time::Duration::from_secs(31))
                    .unwrap();
                let decision = owner
                    .admit(SessionOwnerCommand::CancelTurn {
                        generation: input.generation,
                        turn: fixed_turn(2),
                    })
                    .await;
                let unconfirmed = owner.snapshots().borrow().cancel_unconfirmed.clone();
                assert_eq!(
                    unconfirmed, None,
                    "cancel became unconfirmed while the reader waited after {sent} events"
                );
                panic!(
                    "paced event blocked after {sent} events without an unconfirmed snapshot: {decision:?}"
                );
            } else {
                break;
            }
        }
        sent += 1;
        if paced {
            mailbox_barrier(&owner, &input).await;
        }
    }
    wait_for_writer_backlog(&log).await;
    if cancel {
        setup
            .fixture
            .clock
            .advance(std::time::Duration::from_secs(29))
            .unwrap();
    }
    let answered = setup
        .script
        .finish_prompt(incarnation)
        .expect("pending prompt");
    assert_eq!(answered.input_id, input.input);
    let result = within_steps(
        250_000,
        "terminal settlement while saves held",
        caller.terminal,
    )
    .await
    .expect("prompt settled during the hold");
    assert!(
        result.saved,
        "owner lost the prompt after {sent} events: {:?}",
        result.reply
    );
    script::assert_prompt_end(&input, result);
    assert_eq!(sent, ITEMS, "a slow save stopped the stream");
    assert_eq!(
        setup.owner().snapshots().borrow().owner.incarnation,
        incarnation
    );
    assert_eq!(owner.snapshots().borrow().turn, SessionTurn::Idle);
    assert_eq!(owner.snapshots().borrow().cancel_unconfirmed, None);
    assert_eq!(
        log.head(&key).await.unwrap().unwrap().newest_event_number,
        1
    );

    drop(held);
    within_steps(
        250_000,
        "waiting for TurnEnded on original live attachment after release",
        async {
            loop {
                match live.next_event().await {
                    SessionEvent::TurnEnded { .. } => break,
                    SessionEvent::ResyncRequired { .. } => {
                        panic!("attachment reset before TurnEnded")
                    }
                    _ => {}
                }
            }
        },
    )
    .await;
    let cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
    assert_saved_turn(&cut, &input, ITEMS);
    setup.door.shutdown().await;
    gate.finish().await;
}

fn answer_item(input: &OwnerInput, index: usize) -> SessionLifecycleFact {
    use provider_session_machines::harness_lifecycle::{SessionObservation, StreamTurn};
    use session_event_model::{
        DraftItemBody, ItemCorrelation, ItemFamily, SourceItemKey, TypedItemFact,
    };
    use switchboard_session_payloads::{AssistantBody, BoundedText};

    let text = format!("answer-{index}");
    let correlation = ItemCorrelation {
        family: ItemFamily::AgentMessage,
        source_key: SourceItemKey::AgentNamed(text.clone()),
    };
    SessionLifecycleFact::StreamFlush {
        run: input.generation,
        turn: StreamTurn::Observed(Some(input.turn)),
        observations: vec![
            SessionObservation::Item(TypedItemFact::Drafted {
                correlation: correlation.clone(),
                body: DraftItemBody::Assistant(AssistantBody::Message {
                    text: BoundedText::whole(&text),
                }),
            }),
            SessionObservation::Item(TypedItemFact::Completed { correlation }),
        ],
    }
}

fn assert_saved_items(
    cut: &switchboard_session_events::SessionLogDurableCut,
    input: &OwnerInput,
    items: usize,
) {
    use switchboard_session_payloads::AssistantBody;
    let mut facts = cut.events.iter().map(|saved| &saved.record.payload);
    let turn = input.turn.0.to_string();
    assert!(
        matches!(facts.next(), Some(SessionLogEventPayload::TurnStarted { turn_id }) if turn_id.as_str() == turn)
    );
    for index in 0..items {
        let Some(SessionLogEventPayload::ItemFinished { item }) = facts.next() else {
            panic!("missing finish {index}");
        };
        assert!(
            matches!(&item.body, switchboard_session_payloads::ItemBody::Assistant {
            body: AssistantBody::Message { text }, ..
        } if text.text() == format!("answer-{index}"))
        );
    }
}

fn assert_saved_turn(
    cut: &switchboard_session_events::SessionLogDurableCut,
    input: &OwnerInput,
    items: usize,
) {
    assert_saved_items(cut, input, items);
    let turn = input.turn.0.to_string();
    let mut facts = cut
        .events
        .iter()
        .skip(1 + items)
        .map(|saved| &saved.record.payload);
    assert!(
        matches!(facts.next(), Some(SessionLogEventPayload::TurnEnded {
        turn_id, outcome: switchboard_session_log::TurnEndOutcome::Ended
    }) if turn_id.as_str() == turn)
    );
    assert_eq!(facts.next(), None);
}

#[path = "session_owner_intake_stop_test.rs"]
mod intake_stop;
#[path = "session_owner_record_gap_test.rs"]
mod record_gap;
#[path = "session_owner_replacement_log_test.rs"]
mod replacement_log;
#[path = "session_owner_writer_gate_test.rs"]
mod writer_gate;

async fn wait_for_settled_publications(owner: &SessionOwnerAddress) {
    within_steps(250_000, "waiting for all publisher receipts", async {
        while !owner.publications_settled_for_test() {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

use writer_gate::{load_with_writer_gate, wait_for_writer_backlog};

#[path = "session_owner_save_load_test.rs"]
mod save_load;
#[path = "session_owner_save_order_test.rs"]
mod save_order;
#[path = "session_owner_save_restart_test.rs"]
mod save_restart;
#[path = "session_owner_supervisor_stop_test.rs"]
mod supervisor_stop;
#[path = "session_owner_text_burst_test.rs"]
mod text_burst;

#[tokio::test(flavor = "current_thread")]
async fn a_turn_end_saved_after_ten_seconds_is_retained_and_recovery_is_logged_once() {
    within_steps(2_000_000, "ten-second late save", late_save_recovery()).await;
}

async fn late_save_recovery() {
    use provider_session_machines::session_owner::{HistoryAvailability, PublicationGap};
    use std::time::Duration;
    use tracing_subscriber::layer::SubscriberExt;

    let (sender, mut lines) = mpsc::unbounded_channel();
    let _subscriber =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(RecordEvents(sender)));
    let (mut setup, log, gate) = load_with_writer_gate(ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    })
    .await;
    let owner = setup.owner();
    let mut snapshots = owner.snapshots();
    let incarnation = snapshots.borrow().owner.incarnation;
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let key = switchboard_session_events::session_log_key(&board);
    let mut live = attach_after_load(&setup).await;
    let (input, caller) = setup.start_watcher_turn(&owner).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await;
    while !matches!(live.next_event().await, SessionEvent::TurnStarted { .. }) {}
    let held = gate.hold();
    setup
        .script
        .finish_prompt(incarnation)
        .expect("prompt reply");
    script::assert_prompt_end(&input, caller.terminal.await.unwrap());

    wait_for_writer_backlog(&log).await;
    setup.fixture.clock.advance(Duration::from_secs(9)).unwrap();
    assert_eq!(snapshots.borrow().publication, PublicationStatus::Current);
    setup.fixture.clock.advance(Duration::from_secs(1)).unwrap();
    let incomplete = within_steps(
        250_000,
        "waiting for expired publication in snapshot",
        snapshots.wait_for(|snapshot| {
            matches!(
                snapshot.publication,
                PublicationStatus::Degraded {
                    reason: PublicationGap::Expired,
                    ..
                }
            )
        }),
    )
    .await
    .unwrap()
    .clone();
    assert_eq!(incomplete.history, HistoryAvailability::Unavailable);
    let (level, warning) = lines.try_recv().expect("record warning");
    assert_eq!(level, tracing::Level::WARN);
    assert!(
        warning.contains("session record fell behind")
            && warning.contains(SCRIPTED_SESSION)
            && warning.contains("saveTimedOut")
            && warning.contains("waiting"),
        "{warning}"
    );
    assert_eq!(
        log.head(&key).await.unwrap().unwrap().newest_event_number,
        1
    );

    drop(held);
    within_steps(
        250_000,
        "waiting for TurnEnded on original live attachment after release",
        async {
            loop {
                match live.next_event().await {
                    SessionEvent::TurnEnded { .. } => break,
                    SessionEvent::ResyncRequired { .. } => {
                        panic!("attachment reset before TurnEnded")
                    }
                    _ => {}
                }
            }
        },
    )
    .await;
    // The timed-out receipt is stale. The next rebase confirms the durable cut.
    setup
        .fixture
        .clock
        .advance(Duration::from_secs(10))
        .unwrap();
    within_steps(
        250_000,
        "waiting for confirmed rebase after late save",
        snapshots.wait_for(|snapshot| snapshot.publication == PublicationStatus::Current),
    )
    .await
    .unwrap();
    let (level, recovery) = lines.try_recv().expect("record recovery");
    assert_eq!(level, tracing::Level::INFO);
    assert!(
        recovery.contains("session record caught up") && recovery.contains(SCRIPTED_SESSION),
        "{recovery}"
    );
    let cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
    let turn = input.turn.0.to_string();
    let [start, end] = cut.events.as_slice() else {
        panic!("one turn saved exactly once")
    };
    assert!(
        matches!(&start.record.payload, SessionLogEventPayload::TurnStarted { turn_id } if turn_id.as_str() == turn)
    );
    assert!(
        matches!(&end.record.payload, SessionLogEventPayload::TurnEnded {
        turn_id, outcome: switchboard_session_log::TurnEndOutcome::Ended
    } if turn_id.as_str() == turn)
    );
    setup.door.shutdown().await;
    gate.finish().await;
    assert!(lines.try_recv().is_err());
}

struct RecordEvents(mpsc::UnboundedSender<(tracing::Level, String)>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for RecordEvents {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if event.metadata().target() == "session_access" {
            let mut fields = String::new();
            event.record(
                &mut |key: &tracing::field::Field, value: &dyn std::fmt::Debug| {
                    use std::fmt::Write;
                    write!(fields, "{}={value:?} ", key.name()).unwrap();
                },
            );
            self.0.send((*event.metadata().level(), fields)).unwrap();
        }
    }
}
