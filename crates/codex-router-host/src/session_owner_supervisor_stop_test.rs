//! Two real session doors share one clock and one SQLite writer during supervisor stop.
use super::*;
use crate::{ExternalProviderBinding, ExternalProviderSupervisor};
use std::time::Duration;
use tracing_subscriber::layer::SubscriberExt;

#[path = "session_owner_managed_stop_test.rs"]
mod managed_stop;
#[path = "session_owner_second_stop_test.rs"]
mod second_request;

const TIMEOUT: &str = "external provider runtime shutdown timed out";

struct RecordedTurn {
    session: ScriptedSession,
    input: OwnerInput,
    items: usize,
    connection_stopping: CancellationToken,
    release_connection: CancellationToken,
    connection_stopped: CancellationToken,
}

impl RecordedTurn {
    async fn start(
        fixture: StoreFixture<router_clock::ManualClock>,
        log: &Arc<SessionLogWriter>,
        items: usize,
    ) -> (Self, oneshot::Receiver<OwnedSettlement>) {
        let target = fixture.record_session(SCRIPTED_SESSION).await;
        let controls = ScriptControls {
            work: ScriptedWork::HoldPromptReply,
            ..Default::default()
        };
        let mut session = start_recorded_session(fixture, target, log, controls).await;
        let mut live = attach_after_load(&session).await;
        let owner = session.owner();
        let (input, caller) = session.start_watcher_turn(&owner).await;
        assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
        session
            .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
            .await;
        while !matches!(live.next_event().await, SessionEvent::TurnStarted { .. }) {}
        wait_for_settled_publications(&owner).await;
        (
            Self {
                session,
                input,
                items,
                connection_stopping: CancellationToken::new(),
                release_connection: CancellationToken::new(),
                connection_stopped: CancellationToken::new(),
            },
            caller.terminal,
        )
    }

    async fn queue_answer(&self, terminal: oneshot::Receiver<OwnedSettlement>) {
        self.queue_answer_with(terminal, answer_item).await;
    }

    async fn queue_answer_with(
        &self,
        terminal: oneshot::Receiver<OwnedSettlement>,
        answer: impl Fn(&OwnerInput, usize) -> SessionLifecycleFact,
    ) {
        let owner = self.session.owner();
        let incarnation = owner.snapshots().borrow().owner.incarnation;
        let events = self.session.script.run_events(incarnation).unwrap();
        for index in 0..self.items {
            events.send(answer(&self.input, index)).await.unwrap();
        }
        mailbox_barrier(&owner, &self.input).await;
        self.session.script.finish_prompt(incarnation).unwrap();
        script::assert_prompt_end(&self.input, terminal.await.unwrap());
        assert!(!owner.publications_settled_for_test());
    }

    async fn assert_saved(&self, log: &SessionLogWriter) {
        let board = ProviderIdentity::session_to_board(&self.session.target).unwrap();
        let key = switchboard_session_events::session_log_key(&board);
        let cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
        assert_saved_turn(&cut, &self.input, self.items);
    }
}

struct StopFixture {
    supervisor: ExternalProviderSupervisor,
    turns: [RecordedTurn; 2],
    log: Arc<SessionLogWriter>,
    gate: writer_gate::WriterGate,
    held: (oneshot::Sender<()>, Arc<()>),
    clock: Arc<router_clock::ManualClock>,
}

async fn two_endpoints() -> StopFixture {
    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let first = StoreFixture::new(clock.clone()).await;
    let second = StoreFixture::new(clock.clone()).await;
    let (log, gate) = writer_gate::open_gated_writer(&first).await;
    // The scripted harness requires the same session name on both endpoints.
    // Distinct counts identify each door's warning even with that shared name.
    let (left, left_reply) = RecordedTurn::start(first, &log, 2).await;
    let (right, right_reply) = RecordedTurn::start(second, &log, 5).await;
    let mut turns = [left, right];
    let bindings = turns
        .iter()
        .map(|turn| {
            let slot = Arc::new(std::sync::OnceLock::from(turn.session.door.clone()));
            ExternalProviderBinding::for_fixture_door(
                &turn.session.fixture,
                slot,
                turn.connection_stopping.clone(),
                turn.release_connection.clone(),
                turn.connection_stopped.clone(),
            )
        })
        .collect();
    let supervisor = ExternalProviderSupervisor::new(
        bindings,
        turns[0].session.fixture.store.clone(),
        clock.clone(),
    )
    .unwrap();
    let held = gate.hold();
    turns[0].queue_answer(left_reply).await;
    turns[1].queue_answer(right_reply).await;
    wait_for_writer_backlog(&log).await;
    let endpoints = &supervisor.test_state().endpoints;
    assert_eq!(endpoints.len(), 2);
    if endpoints.keys().next() != Some(&turns[0].session.target.endpoint) {
        turns.swap(0, 1);
    }
    turns[1].release_connection.cancel();
    StopFixture {
        supervisor,
        turns,
        log,
        gate,
        held,
        clock,
    }
}

const WAITING: &str = "session stop waits for unsaved records";
const SAVED: &str = "session saved its waiting records";
const LOST: &str = "session stopped with unsaved records";
const BATCH_LOSS: &str = "session record batch";

type StopLines = mpsc::UnboundedReceiver<(tracing::Level, String)>;

fn stop_lines(lines: &mut StopLines) -> Vec<(tracing::Level, String)> {
    std::iter::from_fn(|| lines.try_recv().ok())
        .filter(|(_, fields)| {
            [WAITING, SAVED, LOST, BATCH_LOSS]
                .iter()
                .any(|message| fields.contains(*message))
        })
        .collect()
}

fn assert_backlogs(lines: &mut StopLines, message: &str, turns: &[RecordedTurn; 2], age_ms: u64) {
    let warnings = stop_lines(lines);
    if message == LOST {
        assert!(
            warnings.iter().all(|(_, line)| !line.contains(BATCH_LOSS)),
            "a second stop must report only the combined backlog per session: {warnings:?}"
        );
    }
    assert_eq!(warnings.len(), 2, "at {age_ms} ms: {warnings:?}");
    for turn in turns {
        let backlog = format!("waiting_publications={} ", turn.items + 1);
        assert!(
            warnings.iter().any(|(level, line)| {
                *level == tracing::Level::WARN
                    && line.contains(message)
                    && line.contains(&format!("session_id={SCRIPTED_SESSION:?} "))
                    && line.contains(&backlog)
                    && (message != LOST || line.contains("refused_publications=0 "))
                    && line.contains(&format!("oldest_unsaved_ms={age_ms} "))
            }),
            "expected {message} for {backlog}at {age_ms} ms, got {warnings:?}"
        );
    }
}

async fn wait_for_both_doors(
    turns: &[RecordedTurn; 2],
    clock: &router_clock::ManualClock,
    stop: &mut (impl Future<Output = Result<(), &'static str>> + Unpin),
) {
    // The session tasks must have time to finish before the first clock step.
    let checkpoint = clock.wait_checkpoint();
    let due = router_clock::ClockInstant::ZERO.after(Duration::from_secs(10));
    within_steps(
        250_000,
        "both doors registered their ten-second waits",
        async {
            loop {
                assert!(futures_util::poll!(&mut *stop).is_pending());
                if turns
                    .iter()
                    .all(|turn| turn.connection_stopped.is_cancelled())
                    && clock
                        .active_waits()
                        .iter()
                        .filter(|wait| {
                            wait.id >= checkpoint
                                && wait.deadline == due
                                && wait.first_polled_at.is_some()
                        })
                        .count()
                        >= 2
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        },
    )
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn supervisor_stop_saves_both_complete_turns_after_five_minutes_of_waiting() {
    within_steps(
        2_000_000,
        "writer held across thirty progress reports",
        async {
            let (sender, mut lines) = mpsc::unbounded_channel();
            let _subscriber = tracing::subscriber::set_default(
                tracing_subscriber::registry().with(RecordEvents(sender)),
            );
            let StopFixture {
                supervisor,
                turns,
                log,
                gate,
                held,
                clock,
            } = two_endpoints().await;
            turns[0].release_connection.cancel();
            let mut stop = Box::pin(supervisor.shutdown());
            wait_for_both_doors(&turns, &clock, &mut stop).await;
            for interval in 1..=30 {
                clock.advance(Duration::from_millis(9_999)).unwrap();
                assert!(futures_util::poll!(&mut stop).is_pending());
                assert!(stop_lines(&mut lines).is_empty());
                clock.advance(Duration::from_millis(1)).unwrap();
                assert!(futures_util::poll!(&mut stop).is_pending());
                assert_backlogs(&mut lines, WAITING, &turns, interval * 10_000);
                for turn in &turns {
                    assert!(!turn.session.door.shutdown_token_for_test().is_cancelled());
                }
                tokio::task::yield_now().await;
            }
            drop(held);
            assert_eq!(stop.await, Ok(()));
            gate.finish().await;
            for turn in &turns {
                turn.assert_saved(&log).await;
            }
            let saved = stop_lines(&mut lines);
            assert_eq!(saved.len(), 2, "{saved:?}");
            assert!(
                saved.iter().all(|(level, line)| {
                    *level == tracing::Level::INFO
                        && line.contains(SAVED)
                        && line.contains(&format!("session_id={SCRIPTED_SESSION:?} "))
                }),
                "{saved:?}"
            );
        },
    )
    .await;
}

async fn wait_for_connections(
    turns: &[RecordedTurn; 2],
    stop: &mut (impl Future<Output = Result<(), &'static str>> + Unpin),
) {
    tokio::select! {
        result = stop => panic!("stop ended before both connections were reached: {result:?}"),
        () = async {
            for turn in turns {
                turn.connection_stopping.cancelled().await;
            }
        } => {}
    }
}

#[tokio::test(flavor = "current_thread")]
async fn supervisor_stop_saves_the_second_endpoint_while_the_first_is_blocked() {
    within_steps(2_000_000, "first connection blocked in map order", async {
        let StopFixture {
            supervisor,
            turns,
            log,
            gate,
            held,
            clock,
        } = two_endpoints().await;
        let free_owner = turns[1].session.owner();
        let mut stop = Box::pin(supervisor.shutdown());
        drop(held);
        wait_for_connections(&turns, &mut stop).await;
        wait_for_settled_publications(&free_owner).await;
        wait_for_settled_publications(&turns[0].session.owner()).await;
        turns[1].assert_saved(&log).await;
        assert!(turns[1].connection_stopped.is_cancelled());
        assert!(!turns[0].connection_stopped.is_cancelled());
        clock.advance(Duration::from_millis(14_999)).unwrap();
        assert!(futures_util::poll!(&mut stop).is_pending());
        clock.advance(Duration::from_millis(1)).unwrap();
        assert_eq!(stop.await, Err(TIMEOUT));
        gate.finish().await;
        turns[0].assert_saved(&log).await;
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn supervisor_stop_after_connection_timeout_saves_both_turns_before_draining_operations() {
    within_steps(2_000_000, "stuck connection and held writer", async {
        let (sender, mut lines) = mpsc::unbounded_channel();
        let _subscriber = tracing::subscriber::set_default(
            tracing_subscriber::registry().with(RecordEvents(sender)),
        );
        let StopFixture {
            supervisor,
            turns,
            log,
            gate,
            held,
            clock,
        } = two_endpoints().await;
        let tasks = supervisor.tracked_operation_tasks_for_test();
        let operation = tasks.token();
        let mut stop = Box::pin(supervisor.shutdown());
        wait_for_connections(&turns, &mut stop).await;
        clock.advance(Duration::from_secs(15)).unwrap();
        assert!(futures_util::poll!(&mut stop).is_pending());
        assert!(stop_lines(&mut lines).is_empty());
        clock.advance(Duration::from_secs(10)).unwrap();
        assert!(futures_util::poll!(&mut stop).is_pending());
        assert_backlogs(&mut lines, WAITING, &turns, 25_000);
        assert!(!tasks.is_closed(), "operation drain must follow the saves");
        drop(held);
        while !tasks.is_closed() {
            assert!(futures_util::poll!(&mut stop).is_pending());
            tokio::task::yield_now().await;
        }
        for turn in &turns {
            turn.assert_saved(&log).await;
        }
        // Even if the operation wait times out too, report the endpoint error.
        clock.advance(Duration::from_millis(9_999)).unwrap();
        assert!(futures_util::poll!(&mut stop).is_pending());
        clock.advance(Duration::from_millis(1)).unwrap();
        assert_eq!(stop.await, Err(TIMEOUT));
        drop(operation);
        gate.finish().await;
        let saved = stop_lines(&mut lines);
        assert_eq!(saved.len(), 2, "{saved:?}");
        assert!(
            saved
                .iter()
                .all(|(level, line)| *level == tracing::Level::INFO && line.contains(SAVED))
        );
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn supervisor_stop_second_request_during_saves_reports_each_remaining_backlog_once() {
    within_steps(2_000_000, "second stop during saves", second_stop(false)).await;
}

#[tokio::test(flavor = "current_thread")]
async fn supervisor_stop_early_second_request_still_stops_both_agents_and_reports_each_backlog() {
    within_steps(
        2_000_000,
        "second request already present",
        second_stop(true),
    )
    .await;
}

async fn second_stop(already_requested: bool) {
    let (sender, mut lines) = mpsc::unbounded_channel();
    let _subscriber =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(RecordEvents(sender)));
    let StopFixture {
        supervisor,
        turns,
        gate,
        held,
        clock,
        ..
    } = two_endpoints().await;
    let stop_now = CancellationToken::new();
    if already_requested {
        stop_now.cancel();
    }
    let mut stop = Box::pin(supervisor.shutdown_with_stop_now(&stop_now));
    if already_requested {
        wait_for_connections(&turns, &mut stop).await;
        assert!(!turns[0].connection_stopped.is_cancelled());
        assert!(stop_lines(&mut lines).is_empty());
    }
    turns[0].release_connection.cancel();
    if !already_requested {
        wait_for_both_doors(&turns, &clock, &mut stop).await;
        clock.advance(Duration::from_secs(10)).unwrap();
        assert!(futures_util::poll!(&mut stop).is_pending());
        assert_backlogs(&mut lines, WAITING, &turns, 10_000);
        clock.advance(Duration::from_secs(1)).unwrap();
        stop_now.cancel();
    }
    while turns
        .iter()
        .any(|turn| !turn.session.door.shutdown_token_for_test().is_cancelled())
    {
        assert!(futures_util::poll!(&mut stop).is_pending());
        tokio::task::yield_now().await;
    }
    for turn in &turns {
        assert!(
            turn.connection_stopped.is_cancelled(),
            "save wait ended before connection shutdown completed"
        );
    }
    let age = if already_requested { 0 } else { 11_000 };
    assert_backlogs(&mut lines, LOST, &turns, age);
    drop(held);
    assert_eq!(stop.await, Ok(()));
    gate.finish().await;
    assert!(stop_lines(&mut lines).is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn supervisor_stop_when_the_writer_ends_reports_the_lost_turn_end() {
    within_steps(
        2_000_000,
        "writer task ended during the stop",
        stop_with_lost_end(false),
    )
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn supervisor_stop_refused_turn_end_is_reported_as_lost_and_never_saved() {
    within_steps(
        2_000_000,
        "log refused a duplicate turn end",
        stop_with_lost_end(true),
    )
    .await;
}

async fn stop_with_lost_end(duplicate: bool) {
    let (sender, mut lines) = mpsc::unbounded_channel();
    let _subscriber =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(RecordEvents(sender)));
    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let fixture = StoreFixture::new(clock.clone()).await;
    let (log, gate) = writer_gate::open_gated_writer(&fixture).await;
    let (turn, terminal) = RecordedTurn::start(fixture, &log, 0).await;
    let board = ProviderIdentity::session_to_board(&turn.session.target).unwrap();
    let key = switchboard_session_events::session_log_key(&board);
    if duplicate {
        // Seed a genuine TurnNotOpen refusal for the subsequent owner batch.
        log.commit_events(
            key.clone(),
            None,
            vec![log.new_event(SessionLogEventPayload::TurnEnded {
                turn_id: turn.input.turn.0.to_string().parse().unwrap(),
                outcome: switchboard_session_log::TurnEndOutcome::Ended,
            })],
        )
        .await
        .unwrap();
    }
    let held = gate.hold();
    turn.queue_answer(terminal).await;
    while log.queued_requests_for_test() == 0 {
        tokio::task::yield_now().await;
    }
    let owner = turn.session.owner();
    assert_eq!(owner.save_status_for_test().unsaved, 1);
    turn.session.door.finish_agent_work().await;
    let stop_now = CancellationToken::new();
    let mut wait = Box::pin(turn.session.door.finish_saves(&stop_now));
    assert!(futures_util::poll!(&mut wait).is_pending());
    clock.advance(Duration::from_secs(10)).unwrap();
    assert!(futures_util::poll!(&mut wait).is_pending());
    let waiting = stop_lines(&mut lines);
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert!(waiting[0].1.contains(WAITING));
    if duplicate {
        drop(held);
        wait.await;
        gate.finish().await;
    } else {
        gate.end_without_saving().await;
        wait.await;
        drop(held);
    }
    let status = owner.save_status_for_test();
    assert_eq!((status.unsaved, status.lost), (0, 1));
    let cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
    if duplicate {
        assert_saved_turn(&cut, &turn.input, 0);
    } else {
        assert_eq!(cut.events.len(), 1);
        assert_saved_items(&cut, &turn.input, 0);
    }
    let result = stop_lines(&mut lines);
    let [(batch_level, batch), (level, line)] = result.as_slice() else {
        panic!("expected one batch warning and one stop summary: {result:?}");
    };
    let (message, reason) = if duplicate {
        ("session record batch refused", "turnNotOpen")
    } else {
        ("session record batch given up", "writerEnded")
    };
    assert_eq!(*batch_level, tracing::Level::WARN);
    assert!(
        batch.contains(message)
            && batch.contains(&format!("session_id={SCRIPTED_SESSION:?} "))
            && batch.contains(&format!("reason={reason:?} ")),
        "{batch}"
    );
    assert_eq!(*level, tracing::Level::WARN);
    assert!(
        line.contains(LOST)
            && line.contains(&format!("session_id={SCRIPTED_SESSION:?} "))
            && line.contains("waiting_publications=0 ")
            && line.contains("refused_publications=1 "),
        "{line}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn supervisor_stop_saves_both_complete_turns_when_the_writer_resumes_after_four_seconds() {
    within_steps(
        2_000_000,
        "writer resumes before either door reports waiting",
        async {
            let (sender, mut lines) = mpsc::unbounded_channel();
            let _subscriber = tracing::subscriber::set_default(
                tracing_subscriber::registry().with(RecordEvents(sender)),
            );
            let StopFixture {
                supervisor,
                turns,
                log,
                gate,
                held,
                clock,
            } = two_endpoints().await;
            turns[0].release_connection.cancel();
            let mut stop = Box::pin(supervisor.shutdown());
            wait_for_both_doors(&turns, &clock, &mut stop).await;
            clock.advance(Duration::from_secs(4)).unwrap();
            assert!(futures_util::poll!(&mut stop).is_pending());
            drop(held);
            assert_eq!(stop.await, Ok(()));
            gate.finish().await;
            for turn in &turns {
                turn.assert_saved(&log).await;
            }
            assert!(stop_lines(&mut lines).is_empty());
        },
    )
    .await;
}
