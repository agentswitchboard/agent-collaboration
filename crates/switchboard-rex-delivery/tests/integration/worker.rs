use hegel::generators as gs;
use router_clock::{ManualClock, RuntimeClock};
use std::{future::Future, sync::Arc, time::Duration};
use switchboard_message_custody::fallback_nudge::{
    FallbackNudgePort, WaitingFallbackBatch, WaitingFallbackPayload as Payload,
};
use switchboard_rex_delivery::{
    domain::{ComposerState, RexFallbackConfig, RexInteractiveHarness, RexNudgeKind},
    registrar::{RexBindRequest, RexBindingRegistrar, RexServices},
    test_support::FakeRex,
    worker::{RexFallbackNudgeHandle, RexFallbackNudgeWorker},
};
use tokio_util::sync::CancellationToken;
use workspace_ids::{ApprovalRequestId, MessageId, SessionRef};

fn id(n: u16) -> String {
    format!("019f0000-0000-7000-8000-{n:012}")
}
fn session(n: u16) -> SessionRef {
    SessionRef {
        machine_id: id(1).parse().unwrap(),
        session_id: format!("chat-{n}").parse().unwrap(),
    }
}
fn message(n: u16) -> MessageId {
    id(n).parse().unwrap()
}
fn approval(n: u16) -> ApprovalRequestId {
    id(n).parse().unwrap()
}
fn direct(n: u16) -> Payload {
    Payload::Direct {
        message_ids: vec![message(n)],
    }
}
fn notice(n: u16) -> Payload {
    Payload::ApprovalNotice {
        approval_ids: vec![approval(n)],
    }
}

struct Rig {
    fake: Arc<FakeRex>,
    clock: Arc<ManualClock>,
    port: Arc<RexFallbackNudgeHandle>,
    worker: std::pin::Pin<Box<dyn Future<Output = ()> + Send>>,
    stop: CancellationToken,
    registrar: RexBindingRegistrar,
}
impl Rig {
    async fn new(skip: bool) -> Self {
        let fake = Arc::new(FakeRex::default());
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let services = RexServices {
            registry: Default::default(),
            delivery: fake.clone(),
            process: fake.clone(),
            admission: fake.clone(),
            clock: clock.clone(),
        };
        let registrar = RexBindingRegistrar(services.clone());
        let (port, worker) = RexFallbackNudgeWorker::new(
            services,
            RexFallbackConfig {
                enabled: true,
                skip_when_focused: skip,
                ..Default::default()
            },
        );
        let stop = CancellationToken::new();
        let rig = Self {
            fake,
            clock,
            port,
            worker: Box::pin(worker.run(stop.clone())),
            stop,
            registrar,
        };
        assert!(rig.bind(1).await);
        rig.fake.state().calls.clear();
        rig
    }
    async fn bind(&self, n: u16) -> bool {
        self.registrar
            .bind(RexBindRequest {
                session: session(n),
                harness: RexInteractiveHarness::Codex,
                server: "unix:///private/test.sock",
                block: &format!("block:{}", id(n)),
                peer_uid: 501,
                peer_pid: 41,
            })
            .await
            .is_ok()
    }
    fn enqueue(&self, n: u16, payload: Payload) {
        self.port.enqueue_waiting(WaitingFallbackBatch {
            target: session(n),
            payload,
        });
    }
    async fn drive(&mut self, secs: u64) {
        self.clock.advance(Duration::from_secs(secs)).unwrap();
        // All fake RPCs are ready. Poll the real worker until its next queue or timer wait.
        tokio::select! {biased; ()=&mut self.worker=>panic!("worker stopped"), ()=std::future::ready(())=>{}}
    }
    fn sent(&self) -> Vec<RexNudgeKind> {
        self.fake
            .state()
            .sent
            .iter()
            .map(|(_, kind)| *kind)
            .collect()
    }
}
#[tokio::test]
async fn quiet_probe_does_not_delay_another_session_or_submit_a_draft() {
    let mut r = Rig::new(false).await;
    assert!(r.bind(2).await);
    r.enqueue(1, notice(1));
    r.enqueue(2, direct(2));
    r.drive(0).await;
    assert_eq!(r.sent(), [RexNudgeKind::Inbox]);
    assert!(r.fake.state().sent.first().unwrap().0.ends_with('2'));
    r.drive(3).await;
    r.fake.state().composer = ComposerState::NonEmpty;
    r.drive(2).await;
    assert_eq!(r.sent().len(), 1);
    r.fake.state().composer = ComposerState::Empty;
    r.drive(60).await;
    r.drive(5).await;
    assert_eq!(r.sent(), [RexNudgeKind::Inbox, RexNudgeKind::Approval]);
    assert!(
        r.fake
            .state()
            .calls
            .ends_with(&["format", "ps", "process", "input"])
    );
    r.stop.cancel();
    r.worker.await;
}
#[tokio::test]
async fn only_positive_nonhuman_or_lost_clients_bypass_sampling() {
    for (client, lost, fast) in [
        (None, false, false),
        (Some("other"), false, false),
        (Some("app"), false, false),
        (Some("future"), false, false),
        (Some("agent"), false, true),
        (Some("cli"), false, true),
        (Some("app"), true, true),
    ] {
        let mut r = Rig::new(false).await;
        r.fake.state().client = client.map(str::to_owned);
        r.fake.state().lost = lost;
        r.enqueue(1, direct(1));
        r.drive(0).await;
        assert_eq!(!r.sent().is_empty(), fast);
        assert_eq!(r.fake.state().calls.contains(&"format"), !fast);
        r.drive(5).await;
        assert_eq!(r.sent(), [RexNudgeKind::Inbox]);
    }
    let mut r = Rig::new(true).await;
    r.enqueue(1, direct(1));
    r.drive(0).await;
    assert!(r.sent().is_empty());
    assert!(!r.fake.state().calls.contains(&"format"));
}
#[tokio::test]
async fn registration_and_each_pre_send_refusal_are_fail_closed() {
    let r = Rig::new(false).await;
    r.fake.state().descendant = false;
    assert!(!r.bind(2).await);
    r.fake.state().descendant = true;
    r.fake.state().admitted = false;
    assert!(!r.bind(2).await);
    for reason in 0..15 {
        let mut r = Rig::new(false).await;
        {
            let mut s = r.fake.state();
            s.focused = false;
            match reason {
                0 => s.password = true,
                1 => s.cooked = true,
                2 => s.disabled = true,
                3 => s.status = "blocked".into(),
                4 => s.status = "new".into(),
                5 => s.failure = Some("view"),
                6 => s.failure = Some("clients"),
                7 => s.pid = 42,
                8 => s.uid = 502,
                9 => s.name = "zsh".into(),
                10 => s.started = None,
                11 => s.closed = true,
                12 => s.instance = id(5).parse().unwrap(),
                13 => s.started = Some(2235),
                _ => s.admitted = false,
            }
        }
        r.enqueue(1, direct(1));
        r.drive(0).await;
        assert!(r.sent().is_empty(), "{reason}");
        assert_eq!(
            r.registrar.0.registry.get(&session(1)).is_none(),
            reason >= 10
        );
    }
}
#[hegel::test(test_cases = 100)]
fn frequent_arrivals_keep_the_first_quiet_deadline(case: hegel::TestCase) {
    let gap = case.draw(gs::integers::<u64>().min_value(1).max_value(4));
    let burst = case.draw(gs::integers::<u16>().min_value(1).max_value(12));
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            let mut r = Rig::new(false).await;
            r.enqueue(1, direct(1));
            r.drive(0).await;
            for second in 1..5 {
                if second % gap == 0 {
                    for n in 1..=burst {
                        r.enqueue(1, notice(n));
                    }
                }
                r.drive(1).await;
                assert!(r.sent().is_empty());
            }
            r.drive(1).await;
            assert_eq!(r.sent(), [RexNudgeKind::Combined]);
            assert_eq!(
                r.clock.monotonic_now(),
                router_clock::ClockInstant::ZERO + Duration::from_secs(5)
            );
            r.enqueue(1, direct(1));
            r.enqueue(1, notice(1));
            r.drive(60).await;
            assert_eq!(r.sent().len(), 1);
        });
}
#[hegel::test(test_cases = 150)]
fn suppressed_approvals_retry_once_unless_observed_or_expired(case: hegel::TestCase) {
    let delay = case.draw(gs::integers::<u64>().min_value(1).max_value(59));
    let cause = case.draw(gs::integers::<u8>().max_value(4));
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            let mut r = Rig::new(false).await;
            r.fake.state().focused = false;
            r.enqueue(1, direct(1));
            r.drive(0).await;
            r.drive(delay).await;
            r.enqueue(1, notice(1));
            r.drive(0).await;
            assert_eq!(r.sent().len(), 1);
            r.fake.state().status = "blocked".into();
            r.drive(60 - delay).await;
            assert_eq!(r.sent().len(), 1);
            r.fake.state().status = "idle".into();
            match cause {
                0 => r
                    .port
                    .notify_approvals_observed(&session(1), &[approval(1)]),
                1 => r.port.notify_approvals_observed(&session(1), &[]),
                2 => r.drive(900).await,
                3 => r.enqueue(
                    1,
                    Payload::Wake {
                        message_ids: vec![message(2)],
                    },
                ),
                _ => {}
            }
            r.drive(60).await;
            let mut expected = vec![RexNudgeKind::Inbox];
            if cause == 3 {
                expected.push(RexNudgeKind::Combined);
            }
            if cause == 4 {
                expected.push(RexNudgeKind::Approval);
            }
            assert_eq!(r.sent(), expected);
            r.port.notify_inbox_read(&session(1), &[message(3)]);
            r.enqueue(1, direct(3));
            r.drive(120).await;
            assert_eq!(r.sent(), expected);
        });
}

#[hegel::test(test_cases = 150)]
fn arbitrary_histories_never_bypass_the_last_guard_or_repeat_delivered_mail(case: hegel::TestCase) {
    let steps = case.draw(gs::integers::<usize>().min_value(10).max_value(70));
    let sequence: Vec<_> = (0..steps)
        .map(|_| {
            (
                case.draw(gs::integers::<u8>().max_value(12)),
                case.draw(gs::integers::<u16>().min_value(1).max_value(8)),
                case.draw(gs::integers::<u64>().max_value(80)),
            )
        })
        .collect();
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            let mut r = Rig::new(false).await;
            let mut last = None;
            let mut quiet = None;
            let mut known = std::collections::BTreeSet::new();
            let mut pending = std::collections::BTreeSet::new();
            let mut valid = true;
            let mut instance_number = 49_u16;
            for (op, n, dt) in sequence {
                let mut elapsed = 0;
                match op {
                    0 | 1 => {
                        if !known.contains(&n) {
                            pending.insert(n);
                        }
                        r.enqueue(
                            1,
                            if op == 0 {
                                direct(n)
                            } else {
                                Payload::Wake {
                                    message_ids: vec![message(n)],
                                }
                            },
                        );
                    }
                    2 => elapsed = dt,
                    3 => r.fake.state().pid = if n % 2 == 0 { 40 } else { 41 },
                    4 => r.fake.state().focused = n % 2 == 0,
                    5 => {
                        r.fake.state().composer = if n % 2 == 0 {
                            ComposerState::Empty
                        } else {
                            ComposerState::NonEmpty
                        }
                    }
                    6 => {
                        r.fake.state().status =
                            if n % 2 == 0 { "working" } else { "blocked" }.into()
                    }
                    7 => {
                        known.insert(n);
                        pending.remove(&n);
                        r.port.notify_inbox_read(&session(1), &[message(n)]);
                    }
                    8 => r.enqueue(1, notice(n)),
                    9 => r
                        .port
                        .notify_approvals_observed(&session(1), &[approval(n)]),
                    10 => {
                        r.fake.state().closed = true;
                        valid = false;
                    }
                    11 => {
                        // Every restart is a new server incarnation, even between two probes.
                        instance_number += 1;
                        r.fake.state().instance = id(instance_number).parse().unwrap();
                        valid = false;
                    }
                    _ => {
                        r.fake.state().closed = false;
                        r.fake.state().pid = 40;
                        assert!(r.bind(1).await);
                        known.clear();
                        pending.clear();
                        last = None;
                        quiet = None;
                        valid = true;
                    }
                }
                let count = r.sent().len();
                r.fake.state().calls.clear();
                r.drive(elapsed).await;
                let now = r.clock.monotonic_now();
                let state = r.fake.state();
                let sampled = state.calls.contains(&"format");
                if state.sent.len() > count {
                    assert!(valid && !state.closed && state.status == "working" && state.pid == 40);
                    assert!(state.calls.ends_with(&["ps", "process", "input"]));
                    if state.focused {
                        assert!(sampled && state.composer == ComposerState::Empty);
                        assert!(quiet.is_some_and(
                            |at| now.saturating_duration_since(at) >= Duration::from_secs(5)
                        ));
                    }
                    if let Some(previous) = last {
                        assert!(now.saturating_duration_since(previous) >= Duration::from_secs(60));
                    }
                    last = Some(now);
                    quiet = None;
                    if state.sent.last().unwrap().1 != RexNudgeKind::Approval {
                        assert!(!pending.is_empty());
                        known.append(&mut pending);
                    }
                } else if sampled
                    && state.composer == ComposerState::Empty
                    && !state.calls.contains(&"ps")
                {
                    quiet.get_or_insert(now);
                } else if !state.calls.is_empty() {
                    quiet = None;
                }
            }
        });
}

#[tokio::test]
async fn transient_foreground_changes_and_replacement_do_not_lose_or_duplicate_mail() {
    let mut r = Rig::new(false).await;
    r.fake.state().focused = false;
    r.fake.state().pid = 42;
    r.enqueue(1, direct(1));
    r.drive(0).await;
    assert!(r.sent().is_empty());
    r.fake.state().pid = 40;
    r.enqueue(1, direct(1));
    r.drive(60).await;
    r.enqueue(1, direct(2));
    r.drive(1).await;
    assert_eq!(r.sent().len(), 1);
    r.drive(59).await;
    assert_eq!(r.sent().len(), 2);
    r.enqueue(1, direct(2));
    r.drive(60).await;
    assert_eq!(r.sent().len(), 2);
    r.fake.state().focused = true;
    r.enqueue(1, notice(4));
    r.drive(0).await;
    assert!(r.bind(1).await);
    r.drive(5).await;
    assert_eq!(r.sent().len(), 2);
    r.enqueue(1, direct(2));
    r.drive(0).await;
    r.drive(5).await;
    assert_eq!(r.sent().len(), 3);
}

#[tokio::test]
async fn two_restarts_inside_one_quiet_window_retire_the_binding() {
    let mut rig = Rig::new(false).await;
    rig.fake.state().instance = id(50).parse().unwrap();
    assert!(rig.bind(1).await);
    rig.enqueue(1, direct(1));
    rig.drive(0).await;
    rig.fake.state().instance = id(51).parse().unwrap();
    rig.drive(2).await;
    rig.fake.state().instance = id(52).parse().unwrap();
    rig.drive(3).await;
    assert!(rig.sent().is_empty());
    assert!(rig.registrar.0.registry.get(&session(1)).is_none());
}

#[tokio::test]
async fn foreign_uid_missing_pid_or_wrong_harness_cannot_replace_an_existing_binding() {
    let rig = Rig::new(false).await;
    let original = rig.registrar.0.registry.get(&session(1)).unwrap();
    assert_eq!(original.binding_id.get_version_num(), 7);
    for (uid, pid, harness) in [
        (502, 41, RexInteractiveHarness::Codex),
        (501, 0, RexInteractiveHarness::Codex),
        (501, 41, RexInteractiveHarness::Claude),
    ] {
        let result = rig
            .registrar
            .bind(RexBindRequest {
                session: session(1),
                harness,
                server: "unix:///private/rex.sock",
                block: &format!("block:{}", id(2)),
                peer_uid: uid,
                peer_pid: pid,
            })
            .await;
        assert!(result.is_err());
        assert_eq!(
            rig.registrar
                .0
                .registry
                .get(&session(1))
                .unwrap()
                .binding_id,
            original.binding_id
        );
    }
}

#[tokio::test]
async fn saturated_queue_does_not_block_and_shutdown_cancels_a_slow_write() {
    let mut rig = Rig::new(false).await;
    rig.fake.state().focused = false;
    rig.fake.state().input_delay = Some((rig.clock.clone(), Duration::from_secs(10)));
    for n in 1..=300 {
        rig.enqueue(1, direct(n));
    }
    rig.drive(0).await;
    assert!(
        rig.clock
            .has_not_due_check_now(router_clock::ClockInstant::ZERO + Duration::from_secs(10))
    );
    rig.stop.cancel();
    tokio::select! {
        biased;
        ()=&mut rig.worker=>{},
        ()=std::future::ready(())=>panic!("shutdown blocked on Rex input")
    }
    assert!(rig.sent().is_empty());
}
