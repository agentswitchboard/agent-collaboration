use super::*;

struct Fixture {
    clock: Arc<ManualClock>,
    address: OwnerAddress,
    handle: SessionOwnerHandle,
    effects: mpsc::UnboundedReceiver<OwnerEffect>,
    stop: CancellationToken,
    worker: tokio::task::JoinHandle<Result<(), OwnerTaskError>>,
}

impl Fixture {
    fn start(refuse_first_batch: bool) -> Self {
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let address = OwnerAddress {
            incarnation: OwnerIncarnation(Uuid::now_v7()),
            connection_epoch: ConnectionEpoch(Uuid::now_v7()),
        };
        let (task, handle) =
            SessionOwnerTask::new(address, clock.clone(), NonZeroUsize::MIN, NonZeroUsize::MIN);
        let (observed, effects) = mpsc::unbounded_channel();
        let stop = CancellationToken::new();
        let worker = tokio::spawn(task.run(
            RecordingPorts {
                observed,
                refuse_first_batch,
            },
            stop.clone(),
        ));
        Self {
            clock,
            address,
            handle,
            effects,
            stop,
            worker,
        }
    }

    fn submit_create(&self, operation: Uuid) -> oneshot::Receiver<Result<(), OwnerCommandRefusal>> {
        self.handle
            .try_submit(self.address, SessionOwnerCommand::Create { operation })
            .expect("the mailbox accepted the create")
    }

    async fn next_effect(&mut self) -> OwnerEffect {
        self.effects.recv().await.expect("owner emitted an effect")
    }

    async fn begin_create(&mut self) -> Uuid {
        let operation = Uuid::now_v7();
        self.submit_create(operation)
            .await
            .expect("received admission")
            .expect("accepted");
        assert!(matches!(
            self.next_effect().await,
            OwnerEffect::Publish(PublicationBatch::Rebase { .. })
        ));
        assert_eq!(
            self.next_effect().await,
            OwnerEffect::Wire(SessionWireRequest::Create { operation })
        );
        operation
    }

    async fn finish(self) {
        self.stop.cancel();
        assert_eq!(self.worker.await.expect("owner task joined"), Ok(()));
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_due_deadline_settles_before_the_full_business_mailbox_is_read() {
    let mut fixture = Fixture::start(false);
    let first = fixture.begin_create().await;
    let budget = Duration::from_secs(30);
    fixture
        .clock
        .not_due_check_now(ClockInstant::ZERO.after(budget))
        .await;

    let second = Uuid::now_v7();
    let admitted_after_deadline = fixture.submit_create(second);
    assert!(matches!(
        fixture.handle.try_submit(
            fixture.address,
            SessionOwnerCommand::Create {
                operation: Uuid::now_v7()
            }
        ),
        Err(OwnerMailboxUnavailable::Busy)
    ));
    fixture
        .clock
        .advance(budget)
        .expect("advance to create deadline");

    assert_eq!(
        fixture.next_effect().await,
        OwnerEffect::CreateSettled {
            operation: first,
            outcome: CreateOutcome::Failed(RemoteEffect::Unknown),
        }
    );
    admitted_after_deadline
        .await
        .expect("new create received")
        .expect("deadline freed admission");
    assert_eq!(
        fixture.next_effect().await,
        OwnerEffect::Wire(SessionWireRequest::Create { operation: second })
    );
    fixture.finish().await;
}

#[tokio::test(flavor = "current_thread")]
async fn reserved_completion_is_delivered_with_a_full_business_mailbox() {
    let mut fixture = Fixture::start(false);
    let first = fixture.begin_create().await;
    let completions = fixture.handle.completion_port();
    let completed = completions
        .reserve(fixture.address)
        .expect("reserve before accepting effect");
    let outstanding: Vec<_> = (0..96)
        .map(|_| completions.reserve(fixture.address).expect("live owner"))
        .collect();

    let second = Uuid::now_v7();
    let admitted_after_completion = fixture.submit_create(second);
    completed.send(OwnerEvent::Create(CreateProgress::Failed {
        operation: first,
        remote: RemoteEffect::None,
    }));

    assert_eq!(
        fixture.next_effect().await,
        OwnerEffect::CreateSettled {
            operation: first,
            outcome: CreateOutcome::Failed(RemoteEffect::None),
        }
    );
    admitted_after_completion
        .await
        .expect("new create received")
        .expect("completion freed admission");
    drop(outstanding);
    assert_eq!(
        fixture.next_effect().await,
        OwnerEffect::Wire(SessionWireRequest::Create { operation: second })
    );
    fixture.finish().await;
}

#[tokio::test(flavor = "current_thread")]
async fn publication_rebases_on_the_injected_clock_without_another_command() {
    let mut fixture = Fixture::start(true);
    let mut snapshots = fixture.handle.snapshots();
    fixture.begin_create().await;
    let refused = snapshots
        .wait_for(|snapshot| matches!(snapshot.publication, PublicationStatus::Degraded { .. }))
        .await
        .expect("refusal is visible")
        .publication;
    let PublicationStatus::Degraded { since, .. } = refused else {
        panic!("publication must show the refused batch");
    };
    let budget = Duration::from_secs(10);
    fixture
        .clock
        .not_due_check_now(ClockInstant::ZERO.after(budget))
        .await;

    fixture.clock.advance(budget).expect("advance to rebase");
    let rebased = fixture.next_effect().await;
    assert!(
        matches!(rebased, OwnerEffect::Publish(PublicationBatch::Rebase { id, .. })
        if id.incarnation == since.incarnation && id.sequence > since.sequence)
    );
    snapshots
        .wait_for(|snapshot| snapshot.publication == PublicationStatus::Current)
        .await
        .expect("confirmed rebase restores Current");
    fixture.finish().await;
}

#[test]
fn only_the_next_task_effect_consumes_the_failure_guard() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let address = OwnerAddress {
        incarnation: OwnerIncarnation(Uuid::now_v7()),
        connection_epoch: ConnectionEpoch(Uuid::now_v7()),
    };
    let (_task, handle) = SessionOwnerTask::new(
        address,
        clock,
        NonZeroUsize::new(32).unwrap(),
        NonZeroUsize::new(16).unwrap(),
    );
    for _ in 0..32 {
        drop(
            handle
                .try_submit(
                    address,
                    SessionOwnerCommand::Create {
                        operation: Uuid::now_v7(),
                    },
                )
                .unwrap(),
        );
    }
    assert!(matches!(
        handle.try_submit(
            address,
            SessionOwnerCommand::Create {
                operation: Uuid::now_v7()
            }
        ),
        Err(OwnerMailboxUnavailable::Busy)
    ));
    let port = handle.completion_port();
    let cancelled = port.fail_next_effect_reservation();
    drop(cancelled);
    drop(port.reserve(address).unwrap());
    let _guard = port.fail_next_effect_reservation();
    drop(
        port.reserve_observation(address)
            .expect("publication bypasses the guard"),
    );
    assert!(matches!(
        handle.completion_port().reserve(address),
        Err(OwnerTaskError::ExecutorStopped)
    ));
    drop(port.reserve(address).expect("failure was consumed"));
    let _work_guard = port.fail_next_effect_reservation();
    assert!(matches!(
        port.reserve_work_reply(address),
        ReplyAdmission::OwnerStopped
    ));
    assert!(matches!(
        port.reserve_work_reply(address),
        ReplyAdmission::Reserved(_)
    ));
}

type PendingPublication = (
    provider_session_machines::session_owner::BatchId,
    OwnerCompletion,
);

struct HeldReceipts(mpsc::UnboundedSender<PendingPublication>);

impl SessionOwnerPorts for HeldReceipts {
    fn execute(
        &mut self,
        address: OwnerAddress,
        effect: OwnerEffect,
        completions: &OwnerCompletionPort,
        _: &mut OwnerCallerWakes,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        if let OwnerEffect::Publish(
            PublicationBatch::Commit { id, .. } | PublicationBatch::Rebase { id, .. },
        ) = effect
        {
            let receipt = completions.reserve_observation(address)?;
            self.0
                .send((id, receipt))
                .map_err(|_| OwnerTaskError::ExecutorStopped)?;
        }
        Ok(None)
    }
}

// The real writer coalesces saves in order. Here the owner sees their receipts
// in arbitrary order, including repeated replies and replies after a rebase.
#[hegel::test(test_cases = 300)]
fn publication_reply_order_never_stops_command_processing(case: hegel::TestCase) {
    use futures_util::FutureExt;
    use hegel::generators as gs;
    use provider_session_machines::session_turn_machine::TurnId;
    use session_event_model::SessionEvent;

    let address = OwnerAddress {
        incarnation: OwnerIncarnation(Uuid::now_v7()),
        connection_epoch: ConnectionEpoch(Uuid::now_v7()),
    };
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (mut task, handle) = SessionOwnerTask::new(
        address,
        clock.clone(),
        NonZeroUsize::MIN,
        NonZeroUsize::new(16).unwrap(),
    );
    let (reply, mut created) = oneshot::channel();
    task.process(
        OwnerMailboxEvent {
            owner: address,
            event: OwnerEvent::Command(SessionOwnerCommand::Create {
                operation: Uuid::now_v7(),
            }),
        },
        None,
        &mut CreateReplySnapshotProbe {
            snapshot: handle.snapshots(),
            reply: Some(reply),
        },
    )
    .unwrap();
    let (SessionLifecycle::Live { generation }, _) = created.try_recv().unwrap() else {
        panic!("creation failed")
    };
    let port = handle.completion_port();
    let stop = CancellationToken::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut running = Box::pin(task.run(HeldReceipts(tx), stop.clone()));
    let mut waiting: Vec<PendingPublication> = Vec::new();
    let mut last = None;
    for step in 0..case.draw(gs::integers::<usize>().min_value(2).max_value(80)) {
        match (case.draw(gs::integers::<u8>().max_value(6)), last) {
            (0 | 1, _) if !waiting.is_empty() => {
                let index = case.draw(gs::integers::<usize>().max_value(waiting.len() - 1));
                let (id, reply) = waiting.swap_remove(index);
                last = Some(id);
                let result = if case.draw(gs::booleans()) {
                    PublicationResult::Applied(id)
                } else {
                    PublicationResult::Refused(id)
                };
                reply.send(OwnerEvent::Publication(result));
            }
            (2, _) => {
                clock.advance(Duration::from_secs(10)).unwrap();
            }
            (3, Some(id)) => {
                port.reserve(address)
                    .unwrap()
                    .send(OwnerEvent::Publication(PublicationResult::Refused(id)));
            }
            _ => {
                let event = OwnerEvent::Stream {
                    run: generation,
                    expected_turn: None,
                    event: SessionEvent::ItemCompleted {
                        item_id: step.to_string(),
                    },
                };
                assert_eq!(
                    port.send_stream(address, event, &stop).now_or_never(),
                    Some(Ok(()))
                );
            }
        }
        let mut decision = handle
            .try_submit(
                address,
                SessionOwnerCommand::CancelTurn {
                    generation,
                    turn: TurnId(Uuid::now_v7()),
                },
            )
            .unwrap();
        assert!(running.as_mut().now_or_never().is_none());
        let refusal = decision
            .try_recv()
            .unwrap()
            .expect_err("idle turn cannot be cancelled");
        assert_eq!(refusal.snapshot.owner, address);
        assert_eq!(
            refusal.snapshot.lifecycle,
            SessionLifecycle::Live { generation }
        );
        while let Ok(receipt) = rx.try_recv() {
            waiting.push(receipt);
        }
    }
    stop.cancel();
    assert_eq!(running.now_or_never(), Some(Ok(())));
}
