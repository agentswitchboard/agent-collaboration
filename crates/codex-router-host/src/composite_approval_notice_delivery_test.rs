use super::{
    APPROVAL_TIER_WRITE_BUDGET, Answer, ApprovalNoticeDeliveryPort, ApprovalRequestId, BoxFuture,
    CentralSessionId, CodexTier, CompositeApprovalNoticeDeliveryPort, FallbackNudgePort,
    ManagedApprovalNoticePort, ResolvedNoticeTarget, SessionRef, StoredCredentialHarness,
    TerminalApprovalOutcome, TerminalApprovalTier, WaitingFallbackBatch, WaitingFallbackPayload,
    WakeStartMode,
};
use crate::push_delivery_test_support::{MACHINE, OTHER_MACHINE, mail_target, manual_clock};
use router_clock::ClockNow as _;
use router_clock::{RuntimeClock, timeout};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use switchboard_message_system::approval_notice_driver::deliver_then_shut_for_test;

#[path = "composite_approval_notice_slow_rex_test.rs"]
mod slow_rex;

struct Managed {
    live: Answer,
    wake: Answer,
    wake_calls: Arc<AtomicUsize>,
    last_mode: Arc<Mutex<Option<WakeStartMode>>>,
}
impl Managed {
    fn live_only(live: Answer) -> Self {
        Self {
            live,
            wake: Answer::NotHere,
            wake_calls: Arc::new(AtomicUsize::new(0)),
            last_mode: Arc::new(Mutex::new(None)),
        }
    }
    fn with_wake(wake: Answer) -> Self {
        Self {
            live: Answer::NotHere,
            wake,
            wake_calls: Arc::new(AtomicUsize::new(0)),
            last_mode: Arc::new(Mutex::new(None)),
        }
    }
}
impl ApprovalNoticeDeliveryPort for Managed {
    fn deliver_notice(
        &self,
        _: CentralSessionId,
        _: ApprovalRequestId,
    ) -> BoxFuture<'static, Answer> {
        Box::pin(std::future::ready(self.live))
    }
}
impl ManagedApprovalNoticePort for Managed {
    fn wake_if_managed(
        &self,
        _: CentralSessionId,
        _: ApprovalRequestId,
        start_mode: WakeStartMode,
    ) -> BoxFuture<'static, Answer> {
        self.wake_calls.fetch_add(1, Ordering::SeqCst);
        *self.last_mode.lock().unwrap() = Some(start_mode);
        Box::pin(std::future::ready(self.wake))
    }
}

#[derive(Default)]
struct Hints(Mutex<Vec<WaitingFallbackBatch>>);
impl FallbackNudgePort for Hints {
    fn enqueue_waiting(&self, batch: WaitingFallbackBatch) {
        self.0.lock().unwrap().push(batch);
    }
    fn notify_inbox_read(&self, _: &SessionRef, _: &[workspace_ids::MessageId]) {}
    fn notify_approvals_observed(&self, _: &SessionRef, _: &[ApprovalRequestId]) {}
}

fn resolved(machine: &str, program: Option<StoredCredentialHarness>) -> ResolvedNoticeTarget {
    ResolvedNoticeTarget {
        target: mail_target(machine),
        program,
    }
}

fn codex_tier(answer: Answer, log: Arc<Mutex<Vec<u8>>>, index: u8) -> CodexTier {
    Arc::new(move |machine, target, text| {
        assert_eq!(machine.as_str(), MACHINE);
        assert_eq!(target, mail_target(MACHINE));
        assert!(text.contains("01934a50-1000-7000-8000-000000000030"));
        log.lock().unwrap().push(index);
        Box::pin(std::future::ready(answer))
    })
}

struct MockTerminal {
    outcome: TerminalApprovalOutcome,
    log: Arc<Mutex<Vec<u8>>>,
    index: u8,
    delay: Option<(Arc<dyn RuntimeClock>, Duration)>,
    call_before_write: bool,
}

impl MockTerminal {
    fn answering(
        answer: Answer,
        log: Arc<Mutex<Vec<u8>>>,
        index: u8,
    ) -> Arc<dyn TerminalApprovalTier> {
        let outcome = if answer == Answer::NotHere {
            TerminalApprovalOutcome::NotHere
        } else {
            TerminalApprovalOutcome::Answered(answer)
        };
        Arc::new(Self {
            outcome,
            log,
            index,
            delay: None,
            call_before_write: answer != Answer::NotHere,
        })
    }

    fn outcome(
        outcome: TerminalApprovalOutcome,
        log: Arc<Mutex<Vec<u8>>>,
        index: u8,
    ) -> Arc<dyn TerminalApprovalTier> {
        let call_before_write = matches!(outcome, TerminalApprovalOutcome::Answered(_));
        Arc::new(Self {
            outcome,
            log,
            index,
            delay: None,
            call_before_write,
        })
    }

    fn stalled_write(clock: Arc<dyn RuntimeClock>) -> Arc<dyn TerminalApprovalTier> {
        Arc::new(Self {
            outcome: TerminalApprovalOutcome::Answered(Answer::Received),
            log: Arc::new(Mutex::new(Vec::new())),
            index: 9,
            delay: Some((clock, Duration::from_secs(10))),
            call_before_write: true,
        })
    }
}

impl TerminalApprovalTier for MockTerminal {
    fn deliver<'a>(
        &'a self,
        machine: &'a workspace_ids::MachineId,
        target: SessionRef,
        text: String,
        on_before_write: Box<dyn FnOnce() + Send + 'a>,
    ) -> BoxFuture<'a, TerminalApprovalOutcome> {
        assert_eq!(machine.as_str(), MACHINE);
        assert_eq!(target, mail_target(MACHINE));
        assert!(text.contains("01934a50-1000-7000-8000-000000000030"));
        self.log.lock().unwrap().push(self.index);
        Box::pin(async move {
            if self.call_before_write {
                on_before_write();
            }
            if let Some((clock, delay)) = &self.delay {
                let res = timeout(
                    clock.as_ref(),
                    APPROVAL_TIER_WRITE_BUDGET,
                    clock.sleep_for(*delay),
                )
                .await;
                if res.is_err() {
                    return TerminalApprovalOutcome::Answered(Answer::NotKnown);
                }
            }
            self.outcome
        })
    }
}

#[tokio::test]
async fn foreign_approval_target_never_reaches_a_local_adapter() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let hints = Arc::new(Hints::default());
    let record = log.clone();
    let unexpected: CodexTier = Arc::new(move |_, target, _| {
        record.lock().unwrap().push(target);
        Box::pin(std::future::ready(Answer::NotHere))
    });
    struct UnexpectedTerminal(Arc<Mutex<Vec<SessionRef>>>);
    impl TerminalApprovalTier for UnexpectedTerminal {
        fn deliver<'a>(
            &'a self,
            _: &'a workspace_ids::MachineId,
            target: SessionRef,
            _: String,
            _: Box<dyn FnOnce() + Send + 'a>,
        ) -> BoxFuture<'a, TerminalApprovalOutcome> {
            self.0.lock().unwrap().push(target);
            Box::pin(std::future::ready(TerminalApprovalOutcome::NotHere))
        }
    }
    for machine in [Some(MACHINE.parse().unwrap()), None] {
        let port = CompositeApprovalNoticeDeliveryPort {
            book: Default::default(),
            machine,
            managed: None,
            lookup: Arc::new(|_| {
                Box::pin(std::future::ready(Ok(Some(resolved(OTHER_MACHINE, None)))))
            }),
            claude: Arc::new(UnexpectedTerminal(log.clone())),
            codex: unexpected.clone(),
            fallback: Some(hints.clone()),
            clock: manual_clock(),
        };
        let answer = port
            .deliver_notice(
                "01934a50-1000-7000-8000-000000000020".parse().unwrap(),
                "01934a50-1000-7000-8000-000000000030".parse().unwrap(),
            )
            .await;
        assert_eq!(answer, Answer::NotHere);
    }
    assert_eq!(
        (log.lock().unwrap().len(), hints.0.lock().unwrap().len()),
        (0, 0),
        "foreign credential must reach neither native adapters nor Rex"
    );
}

#[tokio::test]
async fn rex_approval_precedence_and_shutdown_deadlines() {
    use Answer::{Failed, NotHere, Received};
    for (managed, claude, codex, expected, asked) in [
        (Some(Received), Failed, Failed, Received, 0),
        (Some(Failed), Received, Received, Failed, 0),
        (Some(NotHere), Received, Failed, Received, 1),
        (None, Failed, Received, Failed, 1),
        (None, NotHere, Received, Received, 2),
        (None, NotHere, Failed, Failed, 2),
        (None, NotHere, NotHere, NotHere, 2),
    ] {
        let log = Arc::new(Mutex::new(Vec::new()));
        let hints = Arc::new(Hints::default());
        let clock = manual_clock();
        let port = CompositeApprovalNoticeDeliveryPort {
            book: Default::default(),
            machine: Some(MACHINE.parse().unwrap()),
            managed: managed
                .map(|a| Arc::new(Managed::live_only(a)) as Arc<dyn ManagedApprovalNoticePort>),
            lookup: Arc::new(|_| Box::pin(std::future::ready(Ok(Some(resolved(MACHINE, None)))))),
            claude: MockTerminal::answering(claude, log.clone(), 2),
            codex: codex_tier(codex, log.clone(), 3),
            fallback: Some(hints.clone()),
            clock: clock.clone(),
        };
        let session: CentralSessionId = "01934a50-1000-7000-8000-000000000020".parse().unwrap();
        let request: ApprovalRequestId = "01934a50-1000-7000-8000-000000000030".parse().unwrap();
        let before = clock.monotonic_now();
        let answer = deliver_then_shut_for_test(&port, session.clone(), request.clone()).await;
        assert_eq!(answer, expected);
        assert_eq!(log.lock().unwrap().len(), asked);
        assert_eq!(clock.monotonic_now(), before);
        let batches = hints.0.lock().unwrap().clone();
        assert_eq!(batches.len(), usize::from(expected == NotHere));
        if let Some(batch) = batches.first() {
            assert_eq!(
                batch.payload,
                WaitingFallbackPayload::ApprovalNotice {
                    approval_ids: vec![request.clone()]
                }
            );
        }
        for (lookup, expected) in [(Err(()), Failed), (Ok(None), NotHere)] {
            let mut missing = port.clone();
            missing.lookup = Arc::new(move |_| Box::pin(std::future::ready(lookup.clone())));
            assert_eq!(
                missing
                    .deliver_notice(session.clone(), request.clone())
                    .await,
                expected
            );
            assert_eq!(log.lock().unwrap().len(), asked);
        }
        if expected != NotHere {
            continue;
        }
        for slow_codex in [true, false] {
            let mut slow = port.clone();
            let sleeper = clock.clone();
            if slow_codex {
                slow.codex = Arc::new(move |_, _, _| {
                    let clock = sleeper.clone();
                    Box::pin(async move {
                        clock.sleep_for(Duration::from_secs(10)).await;
                        Received
                    })
                });
            } else {
                slow.claude = MockTerminal::stalled_write(sleeper);
            }
            let mut call = std::pin::pin!(deliver_then_shut_for_test(
                &slow,
                session.clone(),
                request.clone()
            ));
            tokio::select! {biased;_=&mut call=>panic!("early shutdown"),()=std::future::ready(())=>{}}
            clock.advance(Duration::from_secs(5)).unwrap();
            tokio::select! {biased;answer=&mut call=>assert_eq!(answer,Failed),()=std::future::ready(())=>panic!("gate still held")}
            assert_eq!(hints.0.lock().unwrap().len(), 1);
        }
    }
}

#[tokio::test]
async fn two_unknown_writes_use_up_the_one_repeat_across_routes() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let session: CentralSessionId = "01934a50-1000-7000-8000-000000000020".parse().unwrap();
    let request: ApprovalRequestId = "01934a50-1000-7000-8000-000000000030".parse().unwrap();
    let mut port = CompositeApprovalNoticeDeliveryPort {
        book: Default::default(),
        machine: Some(MACHINE.parse().unwrap()),
        managed: None,
        lookup: Arc::new(|_| Box::pin(std::future::ready(Ok(Some(resolved(MACHINE, None)))))),
        claude: MockTerminal::answering(Answer::NotKnown, calls.clone(), 1),
        codex: codex_tier(Answer::NotKnown, calls.clone(), 2),
        fallback: None,
        clock: manual_clock(),
    };
    assert_eq!(
        port.deliver_notice(session.clone(), request.clone()).await,
        Answer::NotKnown
    );
    port.claude = MockTerminal::answering(Answer::NotHere, calls.clone(), 3);
    assert_eq!(
        port.deliver_notice(session.clone(), request.clone()).await,
        Answer::NotKnown
    );
    assert_eq!(
        port.deliver_notice(session, request).await,
        Answer::Received
    );
    assert_eq!(&*calls.lock().unwrap(), &[1, 3, 2]);
}

#[tokio::test]
async fn each_program_asks_only_its_own_step_and_lookup_unavailable_keeps_for_claude() {
    let session: CentralSessionId = "01934a50-1000-7000-8000-000000000020".parse().unwrap();
    let request: ApprovalRequestId = "01934a50-1000-7000-8000-000000000030".parse().unwrap();

    // Cursor & Antigravity: ask NEITHER terminal nor Codex (even if both would fail) -> wake!
    for program in [
        StoredCredentialHarness::Cursor,
        StoredCredentialHarness::Antigravity,
    ] {
        let managed = Arc::new(Managed::with_wake(Answer::Kept));
        let log = Arc::new(Mutex::new(Vec::new()));
        let port = CompositeApprovalNoticeDeliveryPort {
            book: Default::default(),
            machine: Some(MACHINE.parse().unwrap()),
            managed: Some(managed.clone()),
            lookup: Arc::new(move |_| {
                Box::pin(std::future::ready(Ok(Some(resolved(
                    MACHINE,
                    Some(program),
                )))))
            }),
            claude: MockTerminal::answering(Answer::Failed, log.clone(), 1),
            codex: codex_tier(Answer::Failed, log.clone(), 2),
            fallback: None,
            clock: manual_clock(),
        };
        assert_eq!(
            port.deliver_notice(session.clone(), request.clone()).await,
            Answer::Kept
        );
        assert!(log.lock().unwrap().is_empty(), "must skip both tiers");
        assert_eq!(managed.wake_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            *managed.last_mode.lock().unwrap(),
            Some(WakeStartMode::LoadNow)
        );
    }

    // Codex: skips failing Claude terminal completely, asks Codex only.
    {
        let log = Arc::new(Mutex::new(Vec::new()));
        let port = CompositeApprovalNoticeDeliveryPort {
            book: Default::default(),
            machine: Some(MACHINE.parse().unwrap()),
            managed: None,
            lookup: Arc::new(|_| {
                Box::pin(std::future::ready(Ok(Some(resolved(
                    MACHINE,
                    Some(StoredCredentialHarness::Codex),
                )))))
            }),
            claude: MockTerminal::answering(Answer::Failed, log.clone(), 1),
            codex: codex_tier(Answer::Received, log.clone(), 2),
            fallback: None,
            clock: manual_clock(),
        };
        assert_eq!(
            port.deliver_notice(session.clone(), request.clone()).await,
            Answer::Received
        );
        assert_eq!(&*log.lock().unwrap(), &[2]);
    }

    // Claude with LookupUnavailable -> NOT NotKnown, kept with WaitAfterTransientLookup!
    {
        let managed = Arc::new(Managed::with_wake(Answer::Kept));
        let log = Arc::new(Mutex::new(Vec::new()));
        let port = CompositeApprovalNoticeDeliveryPort {
            book: Default::default(),
            machine: Some(MACHINE.parse().unwrap()),
            managed: Some(managed.clone()),
            lookup: Arc::new(|_| {
                Box::pin(std::future::ready(Ok(Some(resolved(
                    MACHINE,
                    Some(StoredCredentialHarness::Claude),
                )))))
            }),
            claude: MockTerminal::outcome(
                TerminalApprovalOutcome::LookupUnavailable,
                log.clone(),
                1,
            ),
            codex: codex_tier(Answer::Failed, log.clone(), 2),
            fallback: None,
            clock: manual_clock(),
        };
        assert_eq!(
            port.deliver_notice(session.clone(), request.clone()).await,
            Answer::Kept
        );
        assert_eq!(&*log.lock().unwrap(), &[1]);
        assert_eq!(
            *managed.last_mode.lock().unwrap(),
            Some(WakeStartMode::WaitAfterTransientLookup)
        );
    }

    // Claude open in unwritable terminal with Rex enabled -> FallbackNudge skips wake at once.
    {
        let managed = Arc::new(Managed::with_wake(Answer::Kept));
        let log = Arc::new(Mutex::new(Vec::new()));
        let hints = Arc::new(Hints::default());
        let port = CompositeApprovalNoticeDeliveryPort {
            book: Default::default(),
            machine: Some(MACHINE.parse().unwrap()),
            managed: Some(managed.clone()),
            lookup: Arc::new(|_| {
                Box::pin(std::future::ready(Ok(Some(resolved(
                    MACHINE,
                    Some(StoredCredentialHarness::Claude),
                )))))
            }),
            claude: MockTerminal::outcome(TerminalApprovalOutcome::FallbackNudge, log.clone(), 1),
            codex: codex_tier(Answer::Failed, log.clone(), 2),
            fallback: Some(hints.clone()),
            clock: manual_clock(),
        };
        assert_eq!(port.deliver_notice(session, request).await, Answer::NotHere);
        assert_eq!(&*log.lock().unwrap(), &[1]);
        assert_eq!(managed.wake_calls.load(Ordering::SeqCst), 0);
        assert_eq!(hints.0.lock().unwrap().len(), 1);
    }
}

#[path = "saved_load_races_test.rs"]
mod saved_load_races;

#[tokio::test]
async fn sleeping_codex_closed_or_unavailable_approval_never_nudges_rex() {
    use switchboard_message_custody::recipient_sessions::{
        DeliveryKind, RecipientSessionAnswer, RecipientSessionDirectory, SavedDelivery,
        SavedDeliveryRead,
    };
    struct Directory(SavedDelivery);
    impl RecipientSessionDirectory for Directory {
        fn query_recipient_session<'a>(
            &'a self,
            _: &'a workspace_ids::SessionId,
        ) -> BoxFuture<'a, RecipientSessionAnswer> {
            panic!("only a saved decision is needed")
        }
        fn saved_delivery<'a>(
            &'a self,
            id: &'a workspace_ids::SessionId,
            kind: DeliveryKind,
        ) -> SavedDeliveryRead<'a> {
            assert_eq!(id, &mail_target(MACHINE).session_id);
            assert_eq!(kind, DeliveryKind::Message);
            Box::pin(std::future::ready(self.0))
        }
    }
    for (state, expected) in [
        (SavedDelivery::Closed, Answer::NotHere),
        (SavedDelivery::Unavailable, Answer::Failed),
    ] {
        let log = Arc::new(Mutex::new(Vec::new()));
        let hints = Arc::new(Hints::default());
        let port = CompositeApprovalNoticeDeliveryPort {
            book: Default::default(),
            machine: Some(MACHINE.parse().unwrap()),
            managed: None,
            lookup: Arc::new(|_| {
                Box::pin(std::future::ready(Ok(Some(resolved(
                    MACHINE,
                    Some(StoredCredentialHarness::Codex),
                )))))
            }),
            claude: MockTerminal::answering(Answer::Failed, log.clone(), 1),
            codex: codex_tier(Answer::NotHere, log.clone(), 2),
            fallback: Some(hints.clone()),
            clock: manual_clock(),
        }
        .with_codex_directory(Arc::new(Directory(state)));
        assert_eq!(
            port.deliver_notice(
                "01934a50-1000-7000-8000-000000000020".parse().unwrap(),
                "01934a50-1000-7000-8000-000000000030".parse().unwrap()
            )
            .await,
            expected
        );
        assert!(log.lock().unwrap().is_empty());
        assert!(hints.0.lock().unwrap().is_empty());
    }
}
