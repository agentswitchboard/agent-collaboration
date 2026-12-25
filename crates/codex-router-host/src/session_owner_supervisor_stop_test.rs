//! Two real session doors share one clock and one SQLite writer during supervisor stop.
use super::*;
use crate::{ExternalProviderBinding, ExternalProviderSupervisor};
use std::time::Duration;
use tracing_subscriber::layer::SubscriberExt;

const TIMEOUT: &str = "external provider runtime shutdown timed out";

struct RecordedTurn {
    session: ScriptedSession,
    input: OwnerInput,
    items: usize,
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
            },
            caller.terminal,
        )
    }

    async fn queue_answer(&self, terminal: oneshot::Receiver<OwnedSettlement>) {
        let owner = self.session.owner();
        let incarnation = owner.snapshots().borrow().owner.incarnation;
        let events = self.session.script.run_events(incarnation).unwrap();
        for index in 0..self.items {
            events.send(answer_item(&self.input, index)).await.unwrap();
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
    held: oneshot::Sender<()>,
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
            ExternalProviderBinding::for_fixture_door(&turn.session.fixture, slot)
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
    StopFixture {
        supervisor,
        turns,
        log,
        gate,
        held,
        clock,
    }
}

fn stop_warnings(lines: &mut mpsc::UnboundedReceiver<(tracing::Level, String)>) -> Vec<String> {
    std::iter::from_fn(|| lines.try_recv().ok())
        .filter(|(_, fields)| fields.contains("session stopped with unsaved records"))
        .map(|(level, fields)| {
            assert_eq!(level, tracing::Level::WARN);
            fields
        })
        .collect()
}

#[tokio::test(flavor = "current_thread")]
async fn supervisor_stop_warns_for_both_endpoints_then_drains_operations_after_timeout() {
    within_steps(
        2_000_000,
        "held writer across both endpoint deadlines",
        async {
            let (sender, mut lines) = mpsc::unbounded_channel();
            let _subscriber = tracing::subscriber::set_default(
                tracing_subscriber::registry().with(RecordEvents(sender)),
            );
            let StopFixture {
                supervisor,
                turns,
                gate,
                held,
                clock,
                ..
            } = two_endpoints().await;
            let tasks = supervisor.tracked_operation_tasks_for_test();
            let operation = tasks.token();
            let mut stop = Box::pin(supervisor.shutdown());
            assert!(futures_util::poll!(&mut stop).is_pending());
            clock.advance(Duration::from_millis(9_999)).unwrap();
            assert!(futures_util::poll!(&mut stop).is_pending());
            assert!(stop_warnings(&mut lines).is_empty());
            clock.advance(Duration::from_millis(1)).unwrap();
            let at_ten = futures_util::poll!(&mut stop);
            let warnings = stop_warnings(&mut lines);
            assert_eq!(
                warnings.len(),
                2,
                "at ten seconds: {at_ten:?}, {warnings:?}"
            );
            for turn in &turns {
                assert!(turn.session.door.shutdown_token_for_test().is_cancelled());
                let backlog = format!("waiting_publications={} ", turn.items + 1);
                assert!(
                    warnings.iter().any(|line| {
                        line.contains(&format!("session_id={SCRIPTED_SESSION:?} "))
                            && line.contains(&backlog)
                            && line.contains("oldest_unsaved_ms=10000 ")
                    }),
                    "{warnings:?}"
                );
            }
            assert!(at_ten.is_pending());
            clock.advance(Duration::from_millis(4_999)).unwrap();
            assert!(futures_util::poll!(&mut stop).is_pending());
            assert!(!tasks.is_closed());
            clock.advance(Duration::from_millis(1)).unwrap();
            assert!(futures_util::poll!(&mut stop).is_pending());
            assert!(tasks.is_closed(), "operation drain starts at 15 seconds");
            // Expire the operation wait too. The endpoint failure must still win.
            clock.advance(Duration::from_secs(10)).unwrap();
            assert_eq!(stop.await, Err(TIMEOUT));
            drop(operation);
            drop(held);
            gate.finish().await;
            assert!(stop_warnings(&mut lines).is_empty());
        },
    )
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn supervisor_stop_saves_the_second_endpoint_while_the_first_is_blocked() {
    within_steps(2_000_000, "first endpoint blocked in map order", async {
        let StopFixture {
            supervisor,
            turns: [blocked, free],
            log,
            gate,
            held,
            clock,
        } = two_endpoints().await;
        let (release, wait) = oneshot::channel::<()>();
        blocked.session.door.spawn_observer_for_test(async move {
            wait.await.unwrap();
        });
        let free_owner = free.session.owner();
        let mut stop = Box::pin(supervisor.shutdown());
        drop(held);
        assert!(futures_util::poll!(&mut stop).is_pending());
        wait_for_settled_publications(&free_owner).await;
        assert!(futures_util::poll!(&mut stop).is_pending());
        free.assert_saved(&log).await;
        assert!(
            free.session.door.shutdown_token_for_test().is_cancelled(),
            "second endpoint was never stopped while the first was blocked"
        );
        clock.advance(Duration::from_secs(15)).unwrap();
        assert_eq!(stop.await, Err(TIMEOUT));
        release.send(()).unwrap();
        gate.finish().await;
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn supervisor_stop_saves_both_complete_turns_when_the_writer_resumes_after_four_seconds() {
    within_steps(
        2_000_000,
        "writer resumes before either door deadline",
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
            let mut stop = Box::pin(supervisor.shutdown());
            assert!(futures_util::poll!(&mut stop).is_pending());
            clock.advance(Duration::from_secs(4)).unwrap();
            assert!(futures_util::poll!(&mut stop).is_pending());
            drop(held);
            assert_eq!(stop.await, Ok(()));
            gate.finish().await;
            for turn in &turns {
                turn.assert_saved(&log).await;
            }
            assert!(stop_warnings(&mut lines).is_empty());
        },
    )
    .await;
}
