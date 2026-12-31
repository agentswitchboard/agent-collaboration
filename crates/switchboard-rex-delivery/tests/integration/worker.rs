use hegel::generators as gs;
use router_clock::{ClockNow, ManualClock};
use std::{future::Future, sync::Arc, time::Duration};
use switchboard_message_custody::fallback_nudge::{
    FallbackNudgePort, WaitingFallbackBatch, WaitingFallbackPayload as Payload,
};
use switchboard_rex_delivery::{
    binding_registry::RexBindingRegistry,
    domain::{
        ComposerState, OpenChat, RexFallbackConfig, RexInteractiveHarness, RexNudgeKind,
        RexUnavailableReason,
    },
    registrar::{RexBindRequest, RexBindingRegistrar, RexServices},
    test_support::FakeRex,
    worker::{RexFallbackNudgeHandle, RexFallbackNudgeWorker},
};
use tokio_util::sync::CancellationToken;
use workspace_ids::{ApprovalRequestId, MessageId, SessionRef};
#[path = "worker_history.rs"]
mod history;
#[path = "saved_panes.rs"]
mod saved_panes;
#[path = "working_chats.rs"]
mod working_chats;
use history::{ApprovalHistory, CampaignReach, draw_config};

fn id(n: u16) -> String {
    format!("019f0000-0000-7000-8000-{n:012}")
}
pub(super) fn session(n: u16) -> SessionRef {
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
pub(super) fn direct(n: u16) -> Payload {
    Payload::Direct {
        message_ids: vec![message(n)],
    }
}
pub(super) fn notice(n: u16) -> Payload {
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
        Self::configured(RexFallbackConfig {
            enabled: true,
            skip_when_focused: skip,
            ..Default::default()
        })
        .await
    }
    async fn configured(config: RexFallbackConfig) -> Self {
        let rig = Self::start(
            Arc::new(FakeRex::default()),
            Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
            config,
        );
        assert!(rig.bind(1).await);
        rig.fake.state().calls.clear();
        rig
    }
    /// Another run of the Router: only Rex, the clock and the store go on.
    fn restarted(&self, config: RexFallbackConfig) -> Self {
        Self::start(self.fake.clone(), self.clock.clone(), config)
    }
    fn start(fake: Arc<FakeRex>, clock: Arc<ManualClock>, config: RexFallbackConfig) -> Self {
        let services = RexServices {
            nudge_enabled: config.enabled,
            registry: RexBindingRegistry::new(fake.clone()),
            delivery: fake.clone(),
            process: fake.clone(),
            admission: fake.clone(),
            open_chat: fake.clone(),
            clock: clock.clone(),
        };
        let registrar = RexBindingRegistrar {
            services: services.clone(),
        };
        let (port, worker) = RexFallbackNudgeWorker::new(services, config);
        let stop = CancellationToken::new();
        Self {
            fake,
            clock,
            port,
            worker: Box::pin(worker.run(stop.clone())),
            stop,
            registrar,
        }
    }
    async fn bind(&self, n: u16) -> bool {
        self.bind_in(n, n, RexInteractiveHarness::Codex)
            .await
            .is_ok()
    }
    async fn bind_in(
        &self,
        chat: u16,
        pane: u16,
        harness: RexInteractiveHarness,
    ) -> Result<(), RexUnavailableReason> {
        self.registrar
            .bind(RexBindRequest {
                session: session(chat),
                harness,
                server: "unix:///private/test.sock",
                block: &format!("block:{}", id(pane)),
                peer_uid: 501,
                peer_pid: 41,
            })
            .await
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
            .ends_with(&["ps", "process", "terminal", "format", "input"])
    );
    r.stop.cancel();
    r.worker.await;
}
#[tokio::test]
async fn only_positive_nonhuman_or_lost_clients_bypass_the_quiet_window() {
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
        assert!(r.fake.state().calls.contains(&"format"));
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
    for reason in 0..26 {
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
                14 => s.admitted = false,
                // Nobody looks at this pane, and still its input line decides.
                15 => s.composer = ComposerState::NonEmpty,
                16 => s.composer = ComposerState::Unrecognized,
                17 => s.composer = ComposerState::ProgramWorking,
                18 => s.status = "working".into(),
                19 => s.status = "error".into(),
                // No sign that it rests.
                20 => s.status = String::new(),
                21 => s.open_chat = OpenChat::NoAnswer,
                22 => s.open_chat = OpenChat::Is("chat-9".parse().unwrap()),
                23 => s.failure = Some("terminal"),
                // No answer about the process is no end of it.
                24 => s.failure = Some("ps"),
                _ => s.failure = Some("format"),
            }
        }
        r.enqueue(1, direct(1));
        r.drive(0).await;
        assert!(r.sent().is_empty(), "{reason}");
        assert_eq!(
            r.registrar.services.registry.get(&session(1)).is_none(),
            // In the last case the pane went to the admitted chat that it shows.
            (10..14).contains(&reason) || reason == 22
        );
    }
}
#[test]
fn frequent_arrivals_keep_the_first_quiet_deadline() {
    history::exercise(
        100,
        &["quiet burst delivered", "focused opt-out"],
        quiet_burst,
    );
}
fn quiet_burst(case: hegel::TestCase) -> usize {
    let config = draw_config(&case);
    let window = config.focused_quiet_window_secs;
    let skip = config.skip_when_focused;
    let cooldown = config.cooldown_secs;
    let gap = case.draw(gs::integers::<u64>().min_value(1).max_value(window - 1));
    let burst = case.draw(gs::integers::<u16>().min_value(1).max_value(12));
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            let mut r = Rig::configured(config).await;
            r.enqueue(1, direct(1));
            r.drive(0).await;
            for second in 1..window {
                if second % gap == 0 {
                    for n in 1..=burst {
                        r.enqueue(1, notice(n));
                    }
                }
                r.drive(1).await;
                assert!(r.sent().is_empty());
            }
            r.drive(1).await;
            assert_eq!(
                r.clock.monotonic_now(),
                router_clock::ClockInstant::ZERO + Duration::from_secs(window)
            );
            if skip {
                assert!(r.sent().is_empty());
                assert!(!r.fake.state().calls.contains(&"format"));
                return 1;
            }
            assert_eq!(r.sent(), [RexNudgeKind::Combined]);
            r.enqueue(1, direct(1));
            r.enqueue(1, notice(1));
            r.drive(cooldown).await;
            r.drive(window).await;
            assert_eq!(r.sent(), [RexNudgeKind::Combined]);
            0
        })
}
#[test]
fn suppressed_approvals_retry_once_unless_observed_or_expired() {
    history::exercise(
        150,
        &[
            "observed id",
            "empty list",
            "expiry",
            "combined retry",
            "approval retry",
        ],
        approval_retry,
    );
}
fn approval_retry(case: hegel::TestCase) -> usize {
    let config = draw_config(&case);
    let cooldown = config.cooldown_secs;
    let delay = case.draw(gs::integers::<u64>().min_value(1).max_value(cooldown - 1));
    let cause = case.draw(gs::integers::<u8>().max_value(4));
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            let mut r = Rig::configured(config).await;
            r.fake.state().focused = false;
            r.enqueue(1, direct(1));
            r.drive(0).await;
            r.drive(delay).await;
            r.enqueue(1, notice(1));
            r.drive(0).await;
            assert_eq!(r.sent().len(), 1);
            r.fake.state().status = "blocked".into();
            r.drive(cooldown - delay).await;
            assert_eq!(r.sent().len(), 1);
            r.fake.state().status = "idle".into();
            match cause {
                0 => r
                    .port
                    .notify_approvals_observed(&session(1), &[approval(1)]),
                1 => r.port.notify_approvals_observed(&session(1), &[]),
                2 => r.drive(3600).await,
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
            if cause != 2 {
                r.enqueue(1, notice(1));
            }
            r.drive(cooldown).await;
            assert_eq!(r.sent(), expected);
        });
    usize::from(cause)
}

#[test]
fn arbitrary_histories_never_bypass_the_last_guard_or_repeat_delivered_mail() {
    let reach = CampaignReach::default();
    hegel::Hegel::new(|case| run_history(case, &reach))
        .settings(hegel::Settings::new().test_cases(150))
        .run();
    reach.assert_exercised();
}

fn run_history(case: hegel::TestCase, reach: &CampaignReach) {
    let config = draw_config(&case);
    let cooldown = Duration::from_secs(config.cooldown_secs);
    let window = Duration::from_secs(config.focused_quiet_window_secs);
    let skip = config.skip_when_focused;
    let steps = case.draw(gs::integers::<usize>().min_value(10).max_value(70));
    let mut sequence = history::boundary_steps(&case, window, cooldown);
    sequence.extend((0..steps).map(|_| {
        (
            case.draw(gs::integers::<u8>().max_value(13)),
            case.draw(gs::integers::<u16>().min_value(1).max_value(8)),
            case.draw(gs::integers::<u64>().max_value(80)),
        )
    }));
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            let mut r = Rig::configured(config.clone()).await;
            let mut last = None;
            let mut quiet = None;
            let mut approvals = ApprovalHistory::default();
            let mut known = std::collections::BTreeSet::new();
            let mut pending = std::collections::BTreeSet::new();
            let mut valid = true;
            let mut instance_number = 49_u16;
            let mut restarted = false;
            for (op, n, dt) in sequence {
                let mut elapsed = 0;
                let mut new_approval = false;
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
                        r.fake.state().composer = match n {
                            1 => ComposerState::NonEmpty,
                            2 => ComposerState::Unrecognized,
                            3 => ComposerState::ProgramWorking,
                            4 => ComposerState::HoldsOurLine(RexNudgeKind::Inbox),
                            5 => ComposerState::HoldsOurLine(RexNudgeKind::Approval),
                            _ => ComposerState::Empty,
                        }
                    }
                    6 => {
                        r.fake.state().status = match n {
                            1 => "blocked",
                            2 | 3 => "working",
                            4 => "",
                            5 | 6 => "done",
                            _ => "idle",
                        }
                        .into()
                    }
                    7 => {
                        known.insert(n);
                        pending.remove(&n);
                        r.port.notify_inbox_read(&session(1), &[message(n)]);
                    }
                    8 => {
                        new_approval = approvals.enqueue(approval(n), r.clock.monotonic_now());
                        r.enqueue(1, notice(n));
                    }
                    9 => {
                        approvals.observe(approval(n));
                        r.port
                            .notify_approvals_observed(&session(1), &[approval(n)]);
                    }
                    10 => {
                        r.fake.state().closed = true;
                        valid = false;
                    }
                    11 => {
                        // Every restart is a new server incarnation, even between two probes.
                        instance_number += 1;
                        r.fake.state().instance = id(instance_number).parse().unwrap();
                        // Rex ends the programs of its panes; the chat is opened anew.
                        r.fake.state().started = Some(i64::from(instance_number) * 10_000);
                        restarted = r.registrar.services.registry.get(&session(1)).is_some();
                        valid = false;
                    }
                    13 => {
                        // What was told is forgotten with the Router; what waits is offered again.
                        r = r.restarted(config.clone());
                        r.drive(0).await;
                        restarted = false;
                        approvals = ApprovalHistory::default();
                        known.clear();
                        pending.clear();
                        last = None;
                        quiet = None;
                        if valid {
                            assert!(r.registrar.services.registry.get(&session(1)).is_some());
                            reach.kept_over_restart();
                        } else {
                            assert!(r.registrar.services.registry.get(&session(1)).is_none());
                            assert!(r.fake.state().saved.is_empty());
                        }
                    }
                    _ => {
                        let binding = |r: &Rig| {
                            let bound = r.registrar.services.registry.get(&session(1));
                            bound.map(|bound| bound.binding_id)
                        };
                        let before = binding(&r);
                        r.fake.state().closed = false;
                        r.fake.state().pid = 40;
                        assert!(r.bind(1).await);
                        if restarted && before.is_none() {
                            reach.rebound();
                        }
                        restarted = false;
                        valid = true;
                        // A binding that still holds stays, with all that waits for it.
                        if binding(&r) != before {
                            approvals = ApprovalHistory::default();
                            known.clear();
                            pending.clear();
                            last = None;
                            quiet = None;
                        } else {
                            reach.kept_when_asked_again();
                        }
                    }
                }
                let count = r.sent().len();
                let composer = r.fake.state().composer;
                r.fake.state().calls.clear();
                r.drive(elapsed).await;
                let now = r.clock.monotonic_now();
                let state = r.fake.state();
                let sampled = state.calls.contains(&"format");
                if state.sent.len() > count {
                    assert_eq!(state.sent.len(), count + 1);
                    assert!(valid && !state.closed && state.pid == 40);
                    assert!(matches!(state.status.as_str(), "idle" | "done"));
                    // Watched or not, the input line is asked for last and was surely ours.
                    assert!(
                        state
                            .calls
                            .ends_with(&["ps", "process", "terminal", "format", "input"])
                    );
                    let kind = state.sent.last().unwrap().1;
                    let left_over = composer == ComposerState::HoldsOurLine(kind);
                    assert!(composer == ComposerState::Empty || left_over);
                    if left_over {
                        reach.left_over();
                    }
                    if state.focused {
                        assert!(!skip);
                        assert!(
                            quiet.is_some_and(|at| now.saturating_duration_since(at) >= window)
                        );
                        reach.focused();
                    }
                    if let Some(previous) = last {
                        assert!(now.saturating_duration_since(previous) >= cooldown);
                    }
                    last = Some(now);
                    quiet = None;
                    if kind != RexNudgeKind::Inbox {
                        approvals.record_delivery(now, left_over);
                    }
                    if kind != RexNudgeKind::Approval {
                        assert!(left_over || !pending.is_empty());
                        known.append(&mut pending);
                    }
                    if kind == RexNudgeKind::Combined {
                        reach.combined();
                    }
                } else if new_approval
                    && state.calls.is_empty()
                    && let Some(previous) = last
                    && now < previous + cooldown
                    && r.clock.has_not_due_check_now(previous + cooldown)
                {
                    reach.cooldown();
                } else if sampled
                    && matches!(
                        composer,
                        ComposerState::Empty | ComposerState::HoldsOurLine(_)
                    )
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
    // The chat was opened anew in its pane. What waited for the old one is not told to it.
    r.fake.state().started = Some(99_999);
    assert!(r.bind(1).await);
    r.drive(5).await;
    assert_eq!(r.sent().len(), 2);
    r.enqueue(1, direct(2));
    r.drive(0).await;
    r.drive(5).await;
    assert_eq!(r.sent().len(), 3);
}

#[tokio::test]
async fn an_earlier_line_that_lacked_its_enter_counts_only_for_what_it_said() {
    let mut r = Rig::new(false).await;
    r.fake.state().focused = false;
    r.fake.state().composer = ComposerState::HoldsOurLine(RexNudgeKind::Inbox);
    r.enqueue(1, direct(1));
    r.enqueue(1, notice(2));
    r.drive(0).await;
    assert_eq!(r.sent(), [RexNudgeKind::Inbox]);
    r.drive(60).await;
    assert_eq!(r.sent(), [RexNudgeKind::Inbox, RexNudgeKind::Approval]);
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
    assert!(rig.registrar.services.registry.get(&session(1)).is_none());
}

#[tokio::test]
async fn foreign_uid_missing_pid_or_wrong_harness_cannot_replace_an_existing_binding() {
    let rig = Rig::new(false).await;
    let original = rig.registrar.services.registry.get(&session(1)).unwrap();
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
                .services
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

#[tokio::test]
async fn waiting_hint_after_a_full_drain_slice_reaches_the_bound_session() {
    let mut rig = Rig::new(false).await;
    for _ in 0..300 {
        rig.port.notify_inbox_read(&session(1), &[message(1)]);
    }
    rig.enqueue(1, direct(2));
    // Let the worker drain the burst before advancing the app client's quiet window.
    rig.drive(0).await;
    assert!(rig.sent().is_empty());
    rig.drive(5).await;
    assert_eq!(rig.sent(), [RexNudgeKind::Inbox]);
    rig.stop.cancel();
    rig.worker.await;
}
