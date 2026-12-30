use super::HelperTurnNotifier;
use crate::helper_turn_notifier::{
    HelperParentLookup, HelperParentResolution, HelperTurnFact, HelperTurnNoticePorts,
    HelperTurnNoticeWrite, HelperTurnOutcome, NotifierFuture, helper_turn_request_id,
};
use central_engine_test_support::reach::ReachTracker;
use hegel::generators as gs;
use session_event_model::{InputId, StopReason};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;
use workspace_model::SessionRef;

const START_MS: i64 = 1_763_380_800_500;
const SEED: u64 = 0x5430_3238_365f_4334;

fn session(id: &str) -> SessionRef {
    SessionRef {
        machine_id: "019f0000-0000-7000-8000-000000000001".parse().unwrap(),
        session_id: id.parse().unwrap(),
    }
}

fn observe_target(id: &str) -> collaboration_protocol::SessionRef {
    collaboration_protocol::SessionRef {
        endpoint: collaboration_protocol::EndpointRef {
            service_id: "019f0000-0000-7000-8000-000000000099"
                .to_owned()
                .try_into()
                .unwrap(),
            endpoint_id: "claude-local".to_owned().try_into().unwrap(),
        },
        session_id: id.to_owned().try_into().unwrap(),
    }
}

struct MockPorts {
    parent: HelperParentResolution,
    title: Option<String>,
    sent: Mutex<Vec<(HelperTurnNoticeWrite, bool)>>,
    notified: Notify,
}

impl HelperTurnNoticePorts for MockPorts {
    fn resolve_parent<'call>(
        &'call self,
        _session_id: &'call str,
        _stopping: bool,
    ) -> NotifierFuture<'call, HelperParentResolution> {
        let parent = self.parent.clone();
        Box::pin(async move { parent })
    }

    fn helper_title<'call>(
        &'call self,
        _session_id: &'call str,
    ) -> NotifierFuture<'call, Option<String>> {
        let title = self.title.clone();
        Box::pin(async move { title })
    }

    fn send_notice<'call>(
        &'call self,
        write: HelperTurnNoticeWrite,
        stopping: bool,
    ) -> NotifierFuture<'call, Result<(), String>> {
        self.sent.lock().unwrap().push((write, stopping));
        self.notified.notify_waiters();
        Box::pin(async { Ok(()) })
    }
}

/// Ports that can hold one chosen helper session inside `resolve_parent` until either
/// `release` becomes true or `stop_waiting` cancels (matching `HostHelperTurnNoticePorts`).
struct GatedPorts {
    held_session: String,
    release: watch::Receiver<bool>,
    stop_waiting: CancellationToken,
    entered_held: Notify,
    resolve_calls: Mutex<Vec<String>>,
    sent: Mutex<Vec<(HelperTurnNoticeWrite, bool)>>,
    sent_count: watch::Sender<usize>,
}

impl GatedPorts {
    fn new(
        held_session: impl Into<String>,
        stop_waiting: CancellationToken,
    ) -> (Arc<Self>, watch::Sender<bool>) {
        let (tx, rx) = watch::channel(false);
        let (sent_count, _) = watch::channel(0);
        (
            Arc::new(Self {
                held_session: held_session.into(),
                release: rx,
                stop_waiting,
                entered_held: Notify::new(),
                resolve_calls: Mutex::new(Vec::new()),
                sent: Mutex::new(Vec::new()),
                sent_count,
            }),
            tx,
        )
    }

    async fn wait_until_sent_count(&self, expected: usize) {
        let _ = self
            .sent_count
            .subscribe()
            .wait_for(|count| *count >= expected)
            .await;
    }
}

impl HelperTurnNoticePorts for GatedPorts {
    fn resolve_parent<'call>(
        &'call self,
        session_id: &'call str,
        stopping: bool,
    ) -> NotifierFuture<'call, HelperParentResolution> {
        let session_id = session_id.to_owned();
        Box::pin(async move {
            self.resolve_calls.lock().unwrap().push(session_id.clone());
            if session_id == self.held_session && !stopping && !self.stop_waiting.is_cancelled() {
                let mut rx = self.release.clone();
                if !*rx.borrow_and_update() {
                    self.entered_held.notify_one();
                    tokio::select! {
                        biased;
                        () = self.stop_waiting.cancelled() => {}
                        _ = rx.wait_for(|released| *released) => {}
                    }
                }
            }
            HelperParentResolution::Resolved {
                helper: session(&session_id),
                observe_target: observe_target(&session_id),
                parent: HelperParentLookup::Session(session("lead-shared")),
            }
        })
    }

    fn helper_title<'call>(
        &'call self,
        _session_id: &'call str,
    ) -> NotifierFuture<'call, Option<String>> {
        Box::pin(async { None })
    }

    fn send_notice<'call>(
        &'call self,
        write: HelperTurnNoticeWrite,
        stopping: bool,
    ) -> NotifierFuture<'call, Result<(), String>> {
        self.sent.lock().unwrap().push((write, stopping));
        self.sent_count.send_modify(|count| *count += 1);
        Box::pin(async { Ok(()) })
    }
}

fn end_turn_normal() -> HelperTurnOutcome {
    HelperTurnOutcome::Ended {
        stop_reason: StopReason::EndTurn,
        local_cause: None,
    }
}

fn end_turn_cancelled() -> HelperTurnOutcome {
    HelperTurnOutcome::Ended {
        stop_reason: StopReason::Cancelled,
        local_cause: None,
    }
}

fn observe_finished_turn(
    notifier: &HelperTurnNotifier,
    session_id: &str,
    turn_id: &str,
    outcome: HelperTurnOutcome,
    started_at_ms: i64,
) {
    observe_open_turn(notifier, session_id, turn_id, started_at_ms);
    notifier.observe_fact(HelperTurnFact::TurnEnded {
        session_id: session_id.to_owned(),
        turn_id: turn_id.to_owned(),
        outcome,
        at_ms: started_at_ms + 10,
    });
}

fn observe_open_turn(
    notifier: &HelperTurnNotifier,
    session_id: &str,
    turn_id: &str,
    started_at_ms: i64,
) {
    notifier.observe_fact(HelperTurnFact::TurnStarted {
        session_id: session_id.to_owned(),
        turn_id: turn_id.to_owned(),
        input_id: Some(InputId::new(format!("in-{turn_id}")).unwrap()),
        started_at_ms,
    });
}

#[tokio::test]
async fn worker_sends_one_notice_for_real_and_restarted_turns_and_skips_quiet_turns() {
    let ports = Arc::new(MockPorts {
        parent: HelperParentResolution::Resolved {
            helper: session("helper-a"),
            observe_target: observe_target("helper-a"),
            parent: HelperParentLookup::Session(session("lead-a")),
        },
        title: Some("Investigator".to_owned()),
        sent: Mutex::new(Vec::new()),
        notified: Notify::new(),
    });
    let (notifier, task) = HelperTurnNotifier::pair(ports.clone());
    let worker = tokio::spawn(task.run());

    let warm = InputId::new("warm-1".to_owned()).unwrap();
    notifier.register_quiet_input(warm.clone());
    notifier.observe_fact(HelperTurnFact::TurnStarted {
        session_id: "helper-a".to_owned(),
        turn_id: "turn-quiet".to_owned(),
        input_id: Some(warm),
        started_at_ms: START_MS,
    });
    notifier.observe_fact(HelperTurnFact::TurnEnded {
        session_id: "helper-a".to_owned(),
        turn_id: "turn-quiet".to_owned(),
        outcome: end_turn_normal(),
        at_ms: START_MS + 100,
    });
    notifier.observe_restart_interrupted(
        "helper-a".to_owned(),
        "turn-cut".to_owned(),
        START_MS + 10,
    );

    notifier.stop_for_router_shutdown();
    worker.await.unwrap();

    let sent = ports.sent.lock().unwrap();
    assert_eq!(sent.len(), 1);
    let (write, _) = &sent[0];
    assert_eq!(write.helper, session("helper-a"));
    assert_eq!(write.parent, session("lead-a"));
    assert!(
        write
            .body
            .as_str()
            .contains("was cut off because the Router stopped")
    );
    assert!(write.body.as_str().contains("\"Investigator\""));
}

#[tokio::test]
async fn router_stop_works_off_queued_turns_notifies_open_non_quiet_turns_and_ignores_later_facts()
{
    let ports = Arc::new(MockPorts {
        parent: HelperParentResolution::Resolved {
            helper: session("helper-a"),
            observe_target: observe_target("helper-a"),
            parent: HelperParentLookup::Session(session("lead-a")),
        },
        title: None,
        sent: Mutex::new(Vec::new()),
        notified: Notify::new(),
    });
    let (notifier, task) = HelperTurnNotifier::pair(ports.clone());
    // Keep an extra clone alive so stop_for_router_shutdown — not sender drop — ends the worker.
    let _retained_clone = notifier.clone();
    let stop_token = notifier.stop_waiting_token();
    let worker = tokio::spawn(task.run());

    // Quiet open turn: must NOT be notified on clean stop.
    let quiet_id = InputId::new("warm-open".to_owned()).unwrap();
    notifier.register_quiet_input(quiet_id.clone());
    notifier.observe_fact(HelperTurnFact::TurnStarted {
        session_id: "helper-a".to_owned(),
        turn_id: "turn-quiet-open".to_owned(),
        input_id: Some(quiet_id),
        started_at_ms: START_MS,
    });

    // Real open turn: MUST be notified on clean stop with started_at_ms request_id and stopping=true.
    notifier.observe_fact(HelperTurnFact::TurnStarted {
        session_id: "helper-a".to_owned(),
        turn_id: "turn-open".to_owned(),
        input_id: Some(InputId::new("work-open".to_owned()).unwrap()),
        started_at_ms: START_MS + 50,
    });

    notifier.stop_for_router_shutdown();
    assert!(stop_token.is_cancelled());

    // Later facts after stop_for_router_shutdown are ignored.
    notifier.observe_fact(HelperTurnFact::TurnEnded {
        session_id: "helper-a".to_owned(),
        turn_id: "turn-open".to_owned(),
        outcome: end_turn_normal(),
        at_ms: START_MS + 500,
    });

    worker.await.unwrap();

    let sent = ports.sent.lock().unwrap();
    assert_eq!(sent.len(), 1);
    let (write, stopping) = &sent[0];
    assert!(
        *stopping,
        "open turn drained during Router stop must set stopping=true"
    );
    assert_eq!(
        write.request_id,
        helper_turn_request_id(
            &session("helper-a"),
            &session("lead-a"),
            "turn-open",
            START_MS + 50,
        )
        .unwrap()
    );
    assert!(
        write
            .body
            .as_str()
            .contains("was cut off because the Router stopped"),
        "clean stop open turn must use Router-stopped wording: {}",
        write.body.as_str()
    );
}

#[tokio::test]
async fn waiting_helper_does_not_block_other_helper_and_follows_when_released() {
    let (notifier, inbox) = HelperTurnNotifier::channel();
    let (ports, release_a) = GatedPorts::new("helper-a", notifier.stop_waiting_token());
    let worker = tokio::spawn(inbox.into_task(ports.clone()).run());

    // Helper A finishes and blocks inside resolve_parent.
    let held = ports.entered_held.notified();
    notifier.observe_restart_interrupted("helper-a".to_owned(), "turn-a".to_owned(), START_MS);
    held.await;

    // While Helper A is still waiting, Helper B finishes and MUST be delivered immediately.
    observe_finished_turn(
        &notifier,
        "helper-b",
        "turn-b",
        end_turn_normal(),
        START_MS + 10,
    );
    ports.wait_until_sent_count(1).await;
    {
        let sent = ports.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0.helper, session("helper-b"));
    }

    // Releasing Helper A lets its notice follow right after.
    release_a.send_replace(true);
    ports.wait_until_sent_count(2).await;

    notifier.stop_for_router_shutdown();
    worker.await.unwrap();

    let sent = ports.sent.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].0.helper, session("helper-b"));
    assert_eq!(sent[1].0.helper, session("helper-a"));
    assert!(
        sent[1]
            .0
            .body
            .as_str()
            .contains("was cut off because the Router stopped")
    );
}

#[tokio::test]
async fn two_notices_for_same_helper_preserve_strict_fifo_order() {
    let (notifier, inbox) = HelperTurnNotifier::channel();
    let (ports, release_a) = GatedPorts::new("helper-a", notifier.stop_waiting_token());
    let worker = tokio::spawn(inbox.into_task(ports.clone()).run());

    // First notice for helper-a blocks in resolve_parent.
    let held = ports.entered_held.notified();
    observe_finished_turn(&notifier, "helper-a", "turn-1", end_turn_normal(), START_MS);
    held.await;

    // Second notice for helper-a arrives while the first is still waiting.
    observe_finished_turn(
        &notifier,
        "helper-a",
        "turn-2",
        end_turn_cancelled(),
        START_MS + 20,
    );

    // Helper B goes through while helper-a's two notices remain queued in order.
    observe_finished_turn(
        &notifier,
        "helper-b",
        "turn-b",
        end_turn_normal(),
        START_MS + 40,
    );
    ports.wait_until_sent_count(1).await;

    // Only one resolve_parent call has started for helper-a while turn-1 is still in flight.
    let a_resolves_while_held = ports
        .resolve_calls
        .lock()
        .unwrap()
        .iter()
        .filter(|id| id.as_str() == "helper-a")
        .count();
    assert_eq!(a_resolves_while_held, 1);

    release_a.send_replace(true);
    ports.wait_until_sent_count(3).await;

    notifier.stop_for_router_shutdown();
    worker.await.unwrap();

    let a_notices: Vec<String> = ports
        .sent
        .lock()
        .unwrap()
        .iter()
        .filter(|(write, _)| write.helper == session("helper-a"))
        .map(|(write, _)| write.body.as_str().to_owned())
        .collect();
    assert_eq!(a_notices.len(), 2);
    assert!(
        a_notices[0].contains("finished its turn"),
        "first notice for helper-a must be turn-1: {a_notices:?}"
    );
    assert!(
        a_notices[1].contains("was stopped"),
        "second notice for helper-a must be turn-2: {a_notices:?}"
    );
}

#[tokio::test]
async fn clean_stop_ends_waits_immediately_and_writes_in_flight_queued_and_open_notices() {
    let (notifier, inbox) = HelperTurnNotifier::channel();
    let _retained = notifier.clone();
    let (ports, _never_released) = GatedPorts::new("helper-a", notifier.stop_waiting_token());
    let worker = tokio::spawn(inbox.into_task(ports.clone()).run());

    // 1. Helper A turn-1 is in flight, waiting in resolve_parent.
    let held = ports.entered_held.notified();
    observe_finished_turn(&notifier, "helper-a", "turn-1", end_turn_normal(), START_MS);
    held.await;

    // 2. Helper A turn-2 is queued behind turn-1.
    observe_finished_turn(
        &notifier,
        "helper-a",
        "turn-2",
        end_turn_cancelled(),
        START_MS + 20,
    );

    // 3. Helper A turn-3 and Helper B turn-b are both open when the Router stops.
    observe_open_turn(&notifier, "helper-a", "turn-3", START_MS + 40);
    observe_open_turn(&notifier, "helper-b", "turn-b", START_MS + 50);

    // Clean stop cancels stop_waiting without releasing the gate; worker must finish and write all 4.
    notifier.stop_for_router_shutdown();
    worker.await.unwrap();

    let sent = ports.sent.lock().unwrap();
    assert_eq!(
        sent.len(),
        4,
        "all in-flight, queued, and open notices written"
    );
    assert!(
        sent.iter().all(|(_, stopping)| *stopping),
        "every notice written after stop_for_router_shutdown must observe stopping=true: {sent:?}"
    );
    let a_bodies: Vec<&str> = sent
        .iter()
        .filter(|(write, _)| write.helper == session("helper-a"))
        .map(|(write, _)| write.body.as_str())
        .collect();
    assert_eq!(a_bodies.len(), 3);
    assert!(a_bodies[0].contains("finished its turn"));
    assert!(a_bodies[1].contains("was stopped"));
    assert!(a_bodies[2].contains("was cut off because the Router stopped"));
    let b_bodies: Vec<&str> = sent
        .iter()
        .filter(|(write, _)| write.helper == session("helper-b"))
        .map(|(write, _)| write.body.as_str())
        .collect();
    assert_eq!(b_bodies.len(), 1);
    assert!(b_bodies[0].contains("was cut off because the Router stopped"));
}

#[derive(Clone, Copy, Debug)]
enum GeneratedStep {
    FinishNormal(usize),
    FinishCancelled(usize),
    ReleaseHeld,
}

#[test]
fn hegel_one_session_held_back_at_random_preserves_progress_order_and_stop_drain() {
    let mut reach = ReachTracker::new(&[
        "other helper delivered while held waits",
        "held session queued multiple notices",
        "held session released before stop",
        "stop drained held session",
    ]);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("worker property runtime");

    hegel::Hegel::new(|case| {
        let session_count = case.draw(gs::integers::<usize>().min_value(2).max_value(4));
        let held_index = case.draw(gs::integers::<usize>().max_value(session_count - 1));
        let leave_open_on_stop = case.draw(gs::booleans());
        let step_count = case.draw(gs::integers::<usize>().min_value(4).max_value(16));
        let mut steps = Vec::with_capacity(step_count);
        for _ in 0..step_count {
            let kind = case.draw(gs::integers::<u8>().max_value(4));
            let step = match kind {
                0..=1 => GeneratedStep::FinishNormal(
                    case.draw(gs::integers::<usize>().max_value(session_count - 1)),
                ),
                2..=3 => GeneratedStep::FinishCancelled(
                    case.draw(gs::integers::<usize>().max_value(session_count - 1)),
                ),
                _ => GeneratedStep::ReleaseHeld,
            };
            steps.push(step);
        }
        runtime.block_on(check_held_session_history(
            session_count,
            held_index,
            leave_open_on_stop,
            steps,
            &mut reach,
        ));
    })
    .settings(hegel::Settings::new().test_cases(100).seed(Some(SEED)))
    .run();

    reach.assert_all_reached();
}

async fn check_held_session_history(
    session_count: usize,
    held_index: usize,
    leave_open_on_stop: bool,
    steps: Vec<GeneratedStep>,
    reach: &mut ReachTracker,
) {
    let held_name = format!("helper-{held_index}");
    let (notifier, inbox) = HelperTurnNotifier::channel();
    let (ports, release_held) = GatedPorts::new(&held_name, notifier.stop_waiting_token());
    let worker = tokio::spawn(inbox.into_task(ports.clone()).run());

    let mut expected_by_session: BTreeMap<String, Vec<&'static str>> = BTreeMap::new();
    let mut seq: i64 = 0;
    let mut released = false;
    let mut held_started_waiting = false;
    let mut held_queued_count: usize = 0;
    let mut non_held_sent_before_release: usize = 0;

    for step in steps {
        match step {
            GeneratedStep::FinishNormal(idx) | GeneratedStep::FinishCancelled(idx) => {
                let is_normal = matches!(step, GeneratedStep::FinishNormal(_));
                let name = format!("helper-{idx}");
                seq += 1;
                let turn_id = format!("t-{seq}");
                let outcome = if is_normal {
                    end_turn_normal()
                } else {
                    end_turn_cancelled()
                };
                let phrase = if is_normal {
                    "finished its turn"
                } else {
                    "was stopped"
                };
                expected_by_session
                    .entry(name.clone())
                    .or_default()
                    .push(phrase);

                let entering_held = idx == held_index && !released && !held_started_waiting;
                let entered = entering_held.then(|| ports.entered_held.notified());
                observe_finished_turn(&notifier, &name, &turn_id, outcome, START_MS + seq);
                if let Some(entered) = entered {
                    entered.await;
                    held_started_waiting = true;
                }
                if idx == held_index && !released {
                    held_queued_count += 1;
                    if held_queued_count >= 2 {
                        reach.mark("held session queued multiple notices");
                    }
                } else if !released {
                    non_held_sent_before_release += 1;
                    ports
                        .wait_until_sent_count(non_held_sent_before_release)
                        .await;
                    if held_started_waiting {
                        reach.mark("other helper delivered while held waits");
                    }
                }
            }
            GeneratedStep::ReleaseHeld => {
                if !released {
                    released = true;
                    release_held.send_replace(true);
                    if held_started_waiting {
                        reach.mark("held session released before stop");
                    }
                }
            }
        }
    }

    if leave_open_on_stop {
        for idx in 0..session_count {
            seq += 1;
            let name = format!("helper-{idx}");
            expected_by_session
                .entry(name.clone())
                .or_default()
                .push("was cut off because the Router stopped");
            observe_open_turn(&notifier, &name, &format!("open-{seq}"), START_MS + seq);
        }
    }

    if held_started_waiting && !released {
        reach.mark("stop drained held session");
    }

    notifier.stop_for_router_shutdown();
    worker.await.unwrap();

    let mut actual_by_session: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (write, _) in ports.sent.lock().unwrap().iter() {
        actual_by_session
            .entry(write.helper.session_id.as_str().to_owned())
            .or_default()
            .push(write.body.as_str().to_owned());
    }

    assert_eq!(
        actual_by_session.len(),
        expected_by_session.len(),
        "every session with notices must be delivered"
    );
    for (name, expected_phrases) in expected_by_session {
        let actual = actual_by_session.get(&name).expect("session delivered");
        assert_eq!(
            actual.len(),
            expected_phrases.len(),
            "notice count mismatch for {name}: {actual:?}"
        );
        for (body, phrase) in actual.iter().zip(expected_phrases.iter()) {
            assert!(
                body.contains(phrase),
                "out-of-order or wrong notice for {name}: expected {phrase:?} in {body:?}"
            );
        }
    }
}

#[tokio::test]
async fn panicking_notice_task_does_not_silence_helper_or_clean_stop() {
    use std::sync::atomic::{AtomicBool, Ordering};

    struct PanicOncePorts {
        panicked: AtomicBool,
        sent: Mutex<Vec<(HelperTurnNoticeWrite, bool)>>,
        sent_count: watch::Sender<usize>,
    }

    impl HelperTurnNoticePorts for PanicOncePorts {
        fn resolve_parent<'call>(
            &'call self,
            session_id: &'call str,
            _stopping: bool,
        ) -> NotifierFuture<'call, HelperParentResolution> {
            let session_id = session_id.to_owned();
            Box::pin(async move {
                assert!(
                    self.panicked.swap(true, Ordering::AcqRel),
                    "injected first-notice panic for {session_id}"
                );
                HelperParentResolution::Resolved {
                    helper: session(&session_id),
                    observe_target: observe_target(&session_id),
                    parent: HelperParentLookup::Session(session("lead-shared")),
                }
            })
        }

        fn helper_title<'call>(
            &'call self,
            _session_id: &'call str,
        ) -> NotifierFuture<'call, Option<String>> {
            Box::pin(async { None })
        }

        fn send_notice<'call>(
            &'call self,
            write: HelperTurnNoticeWrite,
            stopping: bool,
        ) -> NotifierFuture<'call, Result<(), String>> {
            self.sent.lock().unwrap().push((write, stopping));
            self.sent_count.send_modify(|count| *count += 1);
            Box::pin(async { Ok(()) })
        }
    }

    // 1. Live path: first notice panics; second notice for the SAME helper still goes out.
    {
        let (sent_count, _) = watch::channel(0);
        let ports = Arc::new(PanicOncePorts {
            panicked: AtomicBool::new(false),
            sent: Mutex::new(Vec::new()),
            sent_count,
        });
        let (notifier, task) = HelperTurnNotifier::pair(ports.clone());
        let worker = tokio::spawn(task.run());

        observe_finished_turn(
            &notifier,
            "helper-a",
            "t-panic",
            end_turn_normal(),
            START_MS,
        );
        observe_finished_turn(
            &notifier,
            "helper-a",
            "t-after-panic",
            end_turn_cancelled(),
            START_MS + 20,
        );
        let _ = ports
            .sent_count
            .subscribe()
            .wait_for(|count| *count >= 1)
            .await;

        notifier.stop_for_router_shutdown();
        worker.await.unwrap();

        let sent = ports.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].0.body.as_str().contains("was stopped"));
    }

    // 2. Clean-stop drain path: first notice panics while a clean-stop open turn is queued behind it.
    {
        let (sent_count, _) = watch::channel(0);
        let ports = Arc::new(PanicOncePorts {
            panicked: AtomicBool::new(false),
            sent: Mutex::new(Vec::new()),
            sent_count,
        });
        let (notifier, task) = HelperTurnNotifier::pair(ports.clone());
        let worker = tokio::spawn(task.run());

        observe_finished_turn(
            &notifier,
            "helper-a",
            "t-panic",
            end_turn_normal(),
            START_MS,
        );
        observe_open_turn(&notifier, "helper-a", "t-open-on-stop", START_MS + 20);
        notifier.stop_for_router_shutdown();
        worker.await.unwrap();

        let sent = ports.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].1, "clean-stop notice must observe stopping=true");
        assert!(
            sent[0]
                .0
                .body
                .as_str()
                .contains("was cut off because the Router stopped")
        );
    }
}
