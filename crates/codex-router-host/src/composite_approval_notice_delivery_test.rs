use super::{
    Answer, ApprovalNoticeDeliveryPort, ApprovalRequestId, BoxFuture, CentralSessionId,
    CompositeApprovalNoticeDeliveryPort, FallbackNudgePort, ManagedApprovalNoticePort,
    ResolvedNoticeTarget, SessionRef, StoredCredentialHarness, TerminalApprovalOutcome,
    TerminalTier, Tier, WaitingFallbackBatch, WaitingFallbackPayload, wrap_answer_tier_as_terminal,
};
use crate::push_delivery_test_support::{MACHINE, OTHER_MACHINE, mail_target, manual_clock};
use router_clock::RuntimeClock;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use switchboard_message_system::approval_notice_driver::deliver_then_shut_for_test;

struct Managed {
    live: Answer,
    wake: Answer,
    wake_calls: Arc<AtomicUsize>,
}
impl Managed {
    fn live_only(live: Answer) -> Self {
        Self {
            live,
            wake: Answer::NotHere,
            wake_calls: Arc::new(AtomicUsize::new(0)),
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
    ) -> BoxFuture<'static, Answer> {
        self.wake_calls.fetch_add(1, Ordering::SeqCst);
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

fn tier(answer: Answer, log: Arc<Mutex<Vec<u8>>>, index: u8) -> Tier {
    Arc::new(move |machine, target, text| {
        assert_eq!(machine.as_str(), MACHINE);
        assert_eq!(target, mail_target(MACHINE));
        assert!(text.contains("01934a50-1000-7000-8000-000000000030"));
        log.lock().unwrap().push(index);
        Box::pin(std::future::ready(answer))
    })
}

fn terminal_tier(
    outcome: TerminalApprovalOutcome,
    log: Arc<Mutex<Vec<u8>>>,
    index: u8,
) -> TerminalTier {
    Arc::new(move |machine, target, text| {
        assert_eq!(machine.as_str(), MACHINE);
        assert_eq!(target, mail_target(MACHINE));
        assert!(text.contains("01934a50-1000-7000-8000-000000000030"));
        log.lock().unwrap().push(index);
        Box::pin(std::future::ready(outcome))
    })
}

#[tokio::test]
async fn foreign_approval_target_never_reaches_a_local_adapter() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let hints = Arc::new(Hints::default());
    let record = log.clone();
    let unexpected: Tier = Arc::new(move |_, target, _| {
        record.lock().unwrap().push(target);
        Box::pin(std::future::ready(Answer::NotHere))
    });
    for machine in [Some(MACHINE.parse().unwrap()), None] {
        let port = CompositeApprovalNoticeDeliveryPort {
            book: Default::default(),
            machine,
            managed: None,
            lookup: Arc::new(|_| {
                Box::pin(std::future::ready(Ok(Some(resolved(OTHER_MACHINE, None)))))
            }),
            claude: wrap_answer_tier_as_terminal(unexpected.clone()),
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
    // Order: managed live run -> Claude terminal -> Codex.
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
            claude: wrap_answer_tier_as_terminal(tier(claude, log.clone(), 2)),
            codex: tier(codex, log.clone(), 3),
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
            let stalled: Tier = Arc::new(move |_, _, _| {
                let clock = sleeper.clone();
                Box::pin(async move {
                    clock.sleep_for(Duration::from_secs(10)).await;
                    Received
                })
            });
            if slow_codex {
                slow.codex = stalled;
            } else {
                slow.claude = wrap_answer_tier_as_terminal(stalled);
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
async fn rex_ten_second_write_holds_neither_the_notice_gate_nor_wake_delivery() {
    use crate::{
        composite_wake_delivery::{
            CompositeWakeDeliveryPort, WakeDeliveryTier, WakeDeliveryTiers, WakeTierFuture,
            WakeTierOutcome,
        },
        push_delivery_test_support::{ScriptedProof, wake_request},
    };
    use switchboard_message_custody::wake_handover::{
        MessageDelivery, WakeDeliveryPort, WakeDeliveryRequest, WakeHandoverOutcome,
    };
    use switchboard_rex_delivery::{
        domain::{RexFallbackConfig, RexInteractiveHarness, RexNudgeKind},
        registrar::{RexBindRequest, RexBindingRegistrar, RexServices},
        test_support::FakeRex,
        worker::RexFallbackNudgeWorker,
    };
    struct Absent;
    impl WakeDeliveryTier for Absent {
        fn offer_wake<'a>(&'a self, _: &'a WakeDeliveryRequest) -> WakeTierFuture<'a> {
            Box::pin(std::future::ready(WakeTierOutcome::NotMine))
        }
    }
    let clock = manual_clock();
    let fake = Arc::new(FakeRex::default());
    fake.state().input_delay = Some((clock.clone(), Duration::from_secs(10)));
    fake.state().focused = false;
    let services = RexServices {
        registry: Default::default(),
        delivery: fake.clone(),
        process: fake.clone(),
        admission: fake.clone(),
        clock: clock.clone(),
    };
    let target = mail_target(MACHINE);
    RexBindingRegistrar(services.clone())
        .bind(RexBindRequest {
            session: target.clone(),
            harness: RexInteractiveHarness::Codex,
            server: "unix:///private/rex.sock",
            block: "block:019f0000-0000-7000-8000-000000000001",
            peer_uid: 501,
            peer_pid: 41,
        })
        .await
        .unwrap();
    let (handle, worker) = RexFallbackNudgeWorker::new(
        services,
        RexFallbackConfig {
            enabled: true,
            ..Default::default()
        },
    );
    let log = Arc::new(Mutex::new(Vec::new()));
    let approvals = CompositeApprovalNoticeDeliveryPort {
        book: Default::default(),
        machine: Some(MACHINE.parse().unwrap()),
        managed: None,
        lookup: Arc::new(|_| Box::pin(std::future::ready(Ok(Some(resolved(MACHINE, None)))))),
        claude: wrap_answer_tier_as_terminal(tier(Answer::NotHere, log.clone(), 2)),
        codex: tier(Answer::NotHere, log, 3),
        fallback: Some(handle.clone()),
        clock: clock.clone(),
    };
    let wakes = CompositeWakeDeliveryPort::new(
        target.machine_id,
        Arc::new(ScriptedProof::None),
        crate::composite_wake_delivery::tests::unrestricted_directory(),
        WakeDeliveryTiers {
            managed_acp: None,
            codex_app_server: Arc::new(Absent),
            claude_peer: Arc::new(Absent),
        },
    )
    .with_fallback(Some(handle));
    let start = clock.monotonic_now();
    assert_eq!(
        deliver_then_shut_for_test(
            &approvals,
            "01934a50-1000-7000-8000-000000000020".parse().unwrap(),
            "01934a50-1000-7000-8000-000000000030".parse().unwrap()
        )
        .await,
        Answer::NotHere
    );
    assert_eq!(
        wakes
            .deliver_wake(wake_request(MessageDelivery::Auto, false))
            .await
            .unwrap(),
        WakeHandoverOutcome::Deferred
    );
    assert_eq!(clock.monotonic_now(), start);
    let stop = tokio_util::sync::CancellationToken::new();
    let mut task = std::pin::pin!(worker.run(stop.clone()));
    tokio::select! {biased;()=&mut task=>panic!("stopped"),()=std::future::ready(())=>{}}
    assert!(clock.has_not_due_check_now(start.after(Duration::from_secs(10))));
    assert!(fake.state().sent.is_empty());
    clock.advance(Duration::from_secs(10)).unwrap();
    tokio::select! {biased;()=&mut task=>panic!("stopped"),()=std::future::ready(())=>{}}
    assert_eq!(fake.state().sent.first().unwrap().1, RexNudgeKind::Combined);
    stop.cancel();
    task.await;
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
        claude: wrap_answer_tier_as_terminal(tier(Answer::NotKnown, calls.clone(), 1)),
        codex: tier(Answer::NotKnown, calls.clone(), 2),
        fallback: None,
        clock: manual_clock(),
    };
    assert_eq!(
        port.deliver_notice(session.clone(), request.clone()).await,
        Answer::NotKnown
    );
    port.claude = wrap_answer_tier_as_terminal(tier(Answer::NotHere, calls.clone(), 3));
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
async fn non_codex_program_skips_codex_and_unwritable_terminal_with_rex_nudges_at_once() {
    let session: CentralSessionId = "01934a50-1000-7000-8000-000000000020".parse().unwrap();
    let request: ApprovalRequestId = "01934a50-1000-7000-8000-000000000030".parse().unwrap();

    // Non-Codex programs skip Codex even when Codex would answer Failed, and wake managed.
    for program in [
        StoredCredentialHarness::Claude,
        StoredCredentialHarness::Cursor,
        StoredCredentialHarness::Antigravity,
    ] {
        let wake_calls = Arc::new(AtomicUsize::new(0));
        let log = Arc::new(Mutex::new(Vec::new()));
        let hints = Arc::new(Hints::default());
        let port = CompositeApprovalNoticeDeliveryPort {
            book: Default::default(),
            machine: Some(MACHINE.parse().unwrap()),
            managed: Some(Arc::new(Managed {
                live: Answer::NotHere,
                wake: Answer::Kept,
                wake_calls: wake_calls.clone(),
            })),
            lookup: Arc::new(move |_| {
                Box::pin(std::future::ready(Ok(Some(resolved(
                    MACHINE,
                    Some(program),
                )))))
            }),
            claude: wrap_answer_tier_as_terminal(tier(Answer::NotHere, log.clone(), 1)),
            codex: tier(Answer::Failed, log.clone(), 2),
            fallback: Some(hints.clone()),
            clock: manual_clock(),
        };
        assert_eq!(
            port.deliver_notice(session.clone(), request.clone()).await,
            Answer::Kept
        );
        assert_eq!(&*log.lock().unwrap(), &[1], "Codex must not be called");
        assert_eq!(wake_calls.load(Ordering::SeqCst), 1);
        assert!(hints.0.lock().unwrap().is_empty());
    }

    // Open unwritable terminal with Rex enabled: sends Rex nudge at once and never wakes.
    let wake_calls = Arc::new(AtomicUsize::new(0));
    let log = Arc::new(Mutex::new(Vec::new()));
    let hints = Arc::new(Hints::default());
    let unwritable = CompositeApprovalNoticeDeliveryPort {
        book: Default::default(),
        machine: Some(MACHINE.parse().unwrap()),
        managed: Some(Arc::new(Managed {
            live: Answer::NotHere,
            wake: Answer::Kept,
            wake_calls: wake_calls.clone(),
        })),
        lookup: Arc::new(|_| {
            Box::pin(std::future::ready(Ok(Some(resolved(
                MACHINE,
                Some(StoredCredentialHarness::Claude),
            )))))
        }),
        claude: terminal_tier(TerminalApprovalOutcome::FallbackNudge, log.clone(), 1),
        codex: tier(Answer::Failed, log.clone(), 2),
        fallback: Some(hints.clone()),
        clock: manual_clock(),
    };
    assert_eq!(
        unwritable
            .deliver_notice(session.clone(), request.clone())
            .await,
        Answer::NotHere
    );
    assert_eq!(&*log.lock().unwrap(), &[1]);
    assert_eq!(wake_calls.load(Ordering::SeqCst), 0);
    assert_eq!(hints.0.lock().unwrap().len(), 1);
}
