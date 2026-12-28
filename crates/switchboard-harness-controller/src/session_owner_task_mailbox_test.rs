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
        let (task, handle) = SessionOwnerTask::new(address, clock.clone());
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

    async fn begin_create(&mut self) -> (Uuid, provider_session_machines::session_owner::BatchId) {
        let operation = Uuid::now_v7();
        self.submit_create(operation)
            .await
            .expect("received admission")
            .expect("accepted");
        let OwnerEffect::Publish(PublicationBatch::Rebase { id, .. }) = self.next_effect().await
        else {
            panic!("expected the initial rebase");
        };
        assert_eq!(
            self.next_effect().await,
            OwnerEffect::Wire(SessionWireRequest::Create { operation })
        );
        (operation, id)
    }

    async fn finish(self) {
        self.stop.cancel();
        assert_eq!(self.worker.await.expect("owner task joined"), Ok(()));
    }
}

#[tokio::test(flavor = "current_thread")]
async fn carrier_order_queued_answer_supersedes_its_due_create_timer() {
    let mut fixture = Fixture::start(false);
    let (first, _) = fixture.begin_create().await;
    let budget = Duration::from_secs(30);
    fixture
        .clock
        .not_due_check_now(ClockInstant::ZERO.after(budget))
        .await;
    let answer = fixture
        .handle
        .completion_port()
        .reserve(fixture.address)
        .unwrap();
    answer.send(OwnerEvent::Create(CreateProgress::Failed {
        operation: first,
        remote: RemoteEffect::None,
    }));
    let next = Uuid::now_v7();
    let second = fixture.submit_create(next);
    fixture.clock.advance(budget).unwrap();
    assert_eq!(
        fixture.next_effect().await,
        OwnerEffect::CreateSettled {
            operation: first,
            outcome: CreateOutcome::Failed(RemoteEffect::None),
        },
        "the provider answered before expiry; a timeout would report Unknown"
    );
    second
        .await
        .unwrap()
        .expect("the queued answer freed admission before the next command");
    assert_eq!(
        fixture.next_effect().await,
        OwnerEffect::Wire(SessionWireRequest::Create { operation: next })
    );
    fixture.finish().await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_command_already_waiting_is_checked_before_a_due_create_timer() {
    let mut fixture = Fixture::start(false);
    let (first, _) = fixture.begin_create().await;
    let budget = Duration::from_secs(30);
    fixture
        .clock
        .not_due_check_now(ClockInstant::ZERO.after(budget))
        .await;

    let second = Uuid::now_v7();
    let second_decision = fixture.submit_create(second);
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
    assert!(matches!(
        second_decision.await.unwrap().unwrap_err().rejection,
        SessionOwnerRejection::Refused(SessionOwnerRefusal::EffectInProgress(
            provider_session_machines::session_owner::EffectInProgress::Create
        ))
    ));
    fixture
        .submit_create(second)
        .await
        .unwrap()
        .expect("deadline freed admission");
    assert_eq!(
        fixture.next_effect().await,
        OwnerEffect::Wire(SessionWireRequest::Create { operation: second })
    );
    fixture.finish().await;
}

#[tokio::test(flavor = "current_thread")]
async fn reserved_completion_is_delivered_after_queued_commands() {
    let mut fixture = Fixture::start(false);
    let (first, _) = fixture.begin_create().await;
    let completions = fixture.handle.completion_port();
    let completed = completions
        .reserve(fixture.address)
        .expect("reserve before accepting effect");
    let outstanding: Vec<_> = (0..96)
        .map(|_| completions.reserve(fixture.address).expect("live owner"))
        .collect();

    let second = Uuid::now_v7();
    let decisions: Vec<_> = (0..96)
        .map(|_| fixture.submit_create(Uuid::now_v7()))
        .collect();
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
    for decision in decisions {
        assert!(matches!(
            decision.await.unwrap().unwrap_err().rejection,
            SessionOwnerRejection::Refused(SessionOwnerRefusal::EffectInProgress(
                provider_session_machines::session_owner::EffectInProgress::Create
            ))
        ));
    }
    fixture
        .submit_create(second)
        .await
        .unwrap()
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
    let (_, refused) = fixture.begin_create().await;
    let budget = Duration::from_secs(10);
    fixture
        .clock
        .not_due_check_now(ClockInstant::ZERO.after(budget))
        .await;

    fixture.clock.advance(budget).expect("advance to rebase");
    let rebased = fixture.next_effect().await;
    let OwnerEffect::Publish(PublicationBatch::Rebase { id, .. }) = rebased else {
        panic!("no retry after refused initial rebase");
    };
    assert_eq!(id.incarnation, refused.incarnation);
    assert!(id.sequence > refused.sequence);
    fixture.clock.advance(budget).unwrap();
    fixture.handle.drain_events_for_test().await;
    assert!(
        fixture.effects.try_recv().is_err(),
        "no further rebase after success"
    );
    fixture.finish().await;
}

#[test]
fn only_the_next_task_effect_consumes_the_failure_guard() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let address = OwnerAddress {
        incarnation: OwnerIncarnation(Uuid::now_v7()),
        connection_epoch: ConnectionEpoch(Uuid::now_v7()),
    };
    let (_task, handle) = SessionOwnerTask::new(address, clock);
    for _ in 0..10_000 {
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
    let (mut task, handle) = SessionOwnerTask::new(address, clock.clone());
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
