use super::*;
use provider_session_machines::{
    SessionGeneration,
    session_lifecycle_machine::{CloseAttempt, SessionLifecycle},
    session_owner::{
        AuthorizedWork, ConnectionEpoch, CreateProgress, DispatchResult, EffectOutcome,
        OwnerIncarnation, OwnerInput, PromptAdmission, PublicationBatch, PublicationFact,
        PublicationResult, SessionStoreResult, SessionWireRequest,
    },
    session_turn_machine::{SessionTurn, TurnId},
};
use router_clock::ManualClock;
use session_event_model::SessionEvent;
use std::{
    cell::RefCell,
    future::Future,
    pin::Pin,
    rc::Rc,
    task::{Context, Poll, Waker},
    time::Duration,
};
use uuid::Uuid;

#[derive(Debug, Eq, PartialEq)]
enum ObservedIngress {
    Prompt,
    Cancel,
    Rebase,
    Item(String),
    Close,
}

type NestedSendObservation = Rc<RefCell<Option<Poll<Result<(), OwnerTaskError>>>>>;

struct TracingPorts {
    trace: Rc<RefCell<Vec<ObservedIngress>>>,
    refuse_creation: bool,
    fail_stream: bool,
    nested_send: NestedSendObservation,
}

fn item(generation: SessionGeneration, item_id: &str) -> OwnerEvent {
    OwnerEvent::Stream {
        run: generation,
        expected_turn: None,
        event: SessionEvent::ItemCompleted {
            item_id: item_id.to_owned(),
        },
    }
}

fn poll_once<Output>(future: Pin<&mut (impl Future<Output = Output> + ?Sized)>) -> Poll<Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

impl SessionOwnerPorts for TracingPorts {
    fn execute(
        &mut self,
        owner: OwnerAddress,
        effect: OwnerEffect,
        completions: &OwnerCompletionPort,
        _: &mut OwnerCallerWakes,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        Ok(match effect {
            OwnerEffect::Store(
                SessionStoreRequest::MarkDispatch(TurnDispatchMark { input, .. })
                | SessionStoreRequest::MarkQueuedDispatch(input),
            ) => Some(OwnerEvent::Store(SessionStoreResult::Dispatch {
                input,
                outcome: EffectOutcome::Applied,
            })),
            OwnerEffect::Authorize {
                authorization,
                work: AuthorizedWork::Prompt(_),
            } => {
                self.trace.borrow_mut().push(ObservedIngress::Prompt);
                Some(OwnerEvent::Dispatch(DispatchResult::Taken(authorization)))
            }
            OwnerEffect::DrainCancel(_) => {
                self.trace.borrow_mut().push(ObservedIngress::Cancel);
                None
            }
            OwnerEffect::Wire(SessionWireRequest::Create { operation }) => {
                Some(OwnerEvent::Create(CreateProgress::ProviderId {
                    operation,
                    provider_id: "carrier-order-session".into(),
                }))
            }
            OwnerEffect::AdoptProviderId { operation, .. } => {
                Some(OwnerEvent::Create(CreateProgress::Configured {
                    operation,
                    facts: Box::default(),
                }))
            }
            OwnerEffect::ActivateCreated {
                operation, facts, ..
            } => Some(OwnerEvent::Create(CreateProgress::Activated {
                operation,
                facts,
            })),
            OwnerEffect::Publish(PublicationBatch::Rebase { id, .. }) => {
                self.trace.borrow_mut().push(ObservedIngress::Rebase);
                Some(OwnerEvent::Publication(PublicationResult::Applied(id)))
            }
            OwnerEffect::Publish(PublicationBatch::Commit { id, facts }) => {
                for fact in facts {
                    if let PublicationFact::Stream {
                        run,
                        event: SessionEvent::ItemCompleted { item_id },
                    } = fact
                    {
                        if item_id == "continuous"
                            && !self.trace.borrow().contains(&ObservedIngress::Rebase)
                        {
                            if self.trace.borrow().len() >= 128 {
                                return Err(OwnerTaskError::ExecutorStopped);
                            }
                            completions.reserve(owner)?.send(item(run, "continuous"));
                        }
                        self.trace.borrow_mut().push(ObservedIngress::Item(item_id));
                        if self.fail_stream {
                            let retirement = CancellationToken::new();
                            let mut nested = Box::pin(completions.send_stream(
                                owner,
                                item(run, "nested"),
                                &retirement,
                            ));
                            *self.nested_send.borrow_mut() = Some(poll_once(nested.as_mut()));
                            return Err(OwnerTaskError::ExecutorStopped);
                        }
                    }
                }
                Some(OwnerEvent::Publication(
                    if std::mem::take(&mut self.refuse_creation) {
                        PublicationResult::Refused(id)
                    } else {
                        PublicationResult::Applied(id)
                    },
                ))
            }
            OwnerEffect::Wire(SessionWireRequest::Close(_)) => {
                self.trace.borrow_mut().push(ObservedIngress::Close);
                None
            }
            _ => None,
        })
    }
}

type OwnerRunFuture = Pin<Box<dyn Future<Output = Result<(), OwnerTaskError>>>>;

struct OrderingFixture {
    clock: Arc<ManualClock>,
    owner: OwnerAddress,
    generation: SessionGeneration,
    handle: SessionOwnerHandle,
    shutdown: CancellationToken,
    intake_ended: CancellationToken,
    task: OwnerRunFuture,
    trace: Rc<RefCell<Vec<ObservedIngress>>>,
    nested_send: NestedSendObservation,
}

impl OrderingFixture {
    fn start(fail_stream: bool) -> Self {
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let owner = OwnerAddress {
            incarnation: OwnerIncarnation(Uuid::from_u128(
                0x019f_0000_0000_7000_8000_0000_0000_0001,
            )),
            connection_epoch: ConnectionEpoch(Uuid::from_u128(
                0x019f_0000_0000_7000_8000_0000_0000_0002,
            )),
        };
        let trace = Rc::new(RefCell::new(Vec::new()));
        let nested_send = Rc::new(RefCell::new(None));
        let (task, handle) = SessionOwnerTask::new(owner, clock.clone());
        let shutdown = CancellationToken::new();
        let intake_ended = CancellationToken::new();
        let mut task: OwnerRunFuture = Box::pin(task.run_with_intake(
            TracingPorts {
                trace: trace.clone(),
                refuse_creation: !fail_stream,
                fail_stream,
                nested_send: nested_send.clone(),
            },
            shutdown.clone(),
            intake_ended.clone(),
        ));
        let mut accepted = handle
            .try_submit(
                owner,
                SessionOwnerCommand::Create {
                    operation: Uuid::from_u128(0x019f_0000_0000_7000_8000_0000_0000_0003),
                },
            )
            .expect("create submission");
        assert_eq!(poll_once(task.as_mut()), Poll::Pending);
        assert!(matches!(accepted.try_recv(), Ok(Ok(()))));
        let snapshot = handle.snapshots().borrow().clone();
        let SessionLifecycle::Live { generation } = snapshot.lifecycle else {
            panic!("the actual create must be live");
        };
        if !fail_stream {
            assert!(clock.has_not_due_check_now(ClockInstant::ZERO.after(Duration::from_secs(10))));
        }
        trace.borrow_mut().clear();
        Self {
            clock,
            owner,
            generation,
            handle,
            shutdown,
            intake_ended,
            task,
            trace,
            nested_send,
        }
    }

    fn queue_prompt(
        &self,
        operation: Uuid,
        turn: TurnId,
    ) -> oneshot::Receiver<Result<(), OwnerCommandRefusal>> {
        self.handle
            .try_submit(
                self.owner,
                SessionOwnerCommand::Prompt {
                    input: OwnerInput {
                        generation: self.generation,
                        operation,
                        input: session_event_model::InputId::generate(),
                        turn,
                    },
                    admission: PromptAdmission::Direct,
                },
            )
            .unwrap()
    }

    fn queue_close(&self) -> oneshot::Receiver<Result<(), OwnerCommandRefusal>> {
        let closing = SessionOwnerCommand::Close {
            generation: self.generation,
            attempt: CloseAttempt(Uuid::from_u128(0x019f_0000_0000_7000_8000_0000_0000_0004)),
        };
        self.handle
            .try_submit(self.owner, closing)
            .expect("close submission")
    }

    fn queue_ingress(&self) {
        let port = self.handle.completion_port();
        let stale = OwnerAddress {
            connection_epoch: ConnectionEpoch(Uuid::nil()),
            ..self.owner
        };
        let reply = port
            .reserve(self.owner)
            .expect("reserve original owner before sending stream");
        let stale_reply = port.reserve(stale).expect("reserve unrelated address");
        let live_scope = CancellationToken::new();
        let mut observation =
            Box::pin(port.send_stream(self.owner, item(self.generation, "stream"), &live_scope));
        assert_eq!(poll_once(observation.as_mut()), Poll::Ready(Ok(())));
        reply.send(item(self.generation, "reply"));
        stale_reply.send(item(self.generation, "stale address"));
        drop(
            port.reserve(self.owner)
                .expect("ingress never displaces a reply"),
        );
    }
}

#[test]
fn carrier_order_due_timer_drains_only_the_existing_prefix_of_a_continuous_stream() {
    let mut fixture = OrderingFixture::start(false);
    let port = fixture.handle.completion_port();
    for id in ["continuous", "already waiting"] {
        port.reserve(fixture.owner)
            .unwrap()
            .send(item(fixture.generation, id));
    }
    fixture.clock.advance(Duration::from_secs(10)).unwrap();
    assert_eq!(
        poll_once(fixture.task.as_mut()),
        Poll::Pending,
        "new events starved a due timer"
    );
    assert_eq!(
        *fixture.trace.borrow(),
        [
            ObservedIngress::Item("continuous".into()),
            ObservedIngress::Item("already waiting".into()),
            ObservedIngress::Rebase,
            ObservedIngress::Item("continuous".into()),
        ]
    );
}

#[test]
fn carrier_order_cancel_is_issued_before_an_already_queued_burst() {
    let mut fixture = OrderingFixture::start(false);
    let generation = fixture.generation;
    let turn = TurnId(Uuid::now_v7());
    let mut admitted = fixture.queue_prompt(Uuid::now_v7(), turn);
    assert_eq!(poll_once(fixture.task.as_mut()), Poll::Pending);
    admitted.try_recv().unwrap().unwrap();
    assert_eq!(
        fixture.handle.snapshots().borrow().turn,
        SessionTurn::Running { turn }
    );
    fixture.trace.borrow_mut().clear();
    let port = fixture.handle.completion_port();
    for index in 0..96 {
        port.reserve(fixture.owner)
            .unwrap()
            .send(item(generation, &index.to_string()));
    }
    let mut cancel = fixture
        .handle
        .try_submit(
            fixture.owner,
            SessionOwnerCommand::CancelTurn { generation, turn },
        )
        .unwrap();
    assert_eq!(poll_once(fixture.task.as_mut()), Poll::Pending);
    cancel.try_recv().unwrap().unwrap();
    let trace = fixture.trace.borrow();
    assert_eq!(trace.first(), Some(&ObservedIngress::Cancel));
    assert_eq!(trace.len(), 97);
    for (index, entry) in trace[1..].iter().enumerate() {
        assert_eq!(*entry, ObservedIngress::Item(index.to_string()));
    }
}

#[test]
fn carrier_order_cancel_operation_follows_its_still_queued_prompt() {
    let mut fixture = OrderingFixture::start(false);
    let operation = Uuid::now_v7();
    let mut prompt = fixture.queue_prompt(operation, TurnId(Uuid::now_v7()));
    fixture.queue_ingress();
    let mut cancel = fixture
        .handle
        .try_submit(
            fixture.owner,
            SessionOwnerCommand::CancelOperation { target: operation },
        )
        .unwrap();
    assert_eq!(poll_once(fixture.task.as_mut()), Poll::Pending);
    prompt.try_recv().unwrap().unwrap();
    cancel
        .try_recv()
        .unwrap()
        .expect("cancel recognizes the earlier prompt");
    assert_eq!(
        *fixture.trace.borrow(),
        [
            ObservedIngress::Prompt,
            ObservedIngress::Item("stream".into()),
            ObservedIngress::Item("reply".into()),
            ObservedIngress::Cancel,
        ]
    );
}

#[test]
fn carrier_order_intake_stop_refuses_queued_prompt_but_drains_accepted_events() {
    let mut fixture = OrderingFixture::start(false);
    let mut prompt = fixture.queue_prompt(Uuid::now_v7(), TurnId(Uuid::now_v7()));
    fixture.queue_ingress();
    fixture.intake_ended.cancel();
    assert_eq!(poll_once(fixture.task.as_mut()), Poll::Ready(Ok(())));
    assert!(matches!(
        prompt.try_recv(),
        Err(oneshot::error::TryRecvError::Closed)
    ));
    assert_eq!(
        *fixture.trace.borrow(),
        [
            ObservedIngress::Item("stream".into()),
            ObservedIngress::Item("reply".into()),
        ]
    );
    assert_eq!(fixture.handle.snapshots().borrow().turn, SessionTurn::Idle);
}

#[test]
fn carrier_order_queued_text_and_reply_precede_close_and_due_timer() {
    let mut fixture = OrderingFixture::start(false);
    fixture.queue_ingress();
    let mut accepted = fixture.queue_close();
    fixture.clock.advance(Duration::from_secs(10)).unwrap();
    assert_eq!(poll_once(fixture.task.as_mut()), Poll::Pending);
    assert_eq!(
        *fixture.trace.borrow(),
        [
            ObservedIngress::Item("stream".into()),
            ObservedIngress::Item("reply".into()),
            ObservedIngress::Close,
            ObservedIngress::Rebase,
        ]
    );
    assert!(matches!(accepted.try_recv(), Ok(Ok(()))));
}

#[test]
fn carrier_order_text_arriving_while_closing_still_precedes_the_due_timer() {
    let mut fixture = OrderingFixture::start(false);
    let mut accepted = fixture.queue_close();
    fixture.queue_ingress();
    fixture.clock.advance(Duration::from_secs(10)).unwrap();
    let poll = poll_once(fixture.task.as_mut());
    drop(fixture.task);
    assert_eq!(poll, Poll::Pending);
    assert_eq!(
        *fixture.trace.borrow(),
        [
            ObservedIngress::Close,
            ObservedIngress::Item("stream".into()),
            ObservedIngress::Item("reply".into()),
            ObservedIngress::Rebase,
        ],
        "owner must publish late text while closing, before the due alarm, and reject the stale stamp"
    );
    assert!(matches!(accepted.try_recv(), Ok(Ok(()))));
    assert!(matches!(
        fixture.handle.snapshots().borrow().lifecycle,
        SessionLifecycle::Closing { .. }
    ));
}

#[test]
fn owner_task_shutdown_wins_a_ready_deadline_queued_ingress_and_command() {
    let mut fixture = OrderingFixture::start(false);
    let mut accepted = fixture.queue_close();
    fixture.queue_ingress();
    fixture.clock.advance(Duration::from_secs(10)).unwrap();
    fixture.shutdown.cancel();
    let poll = poll_once(fixture.task.as_mut());
    drop(fixture.task);

    assert_eq!(
        poll,
        Poll::Ready(Ok(())),
        "shutdown ends the owner before any other ready arm"
    );
    assert!(
        fixture.trace.borrow().is_empty(),
        "shutdown cannot promise observation of queued replies or events"
    );
    assert!(matches!(
        accepted.try_recv(),
        Err(oneshot::error::TryRecvError::Closed)
    ));
}

#[test]
fn owner_task_accepts_a_nested_send_during_a_failing_outbox_effect() {
    let mut fixture = OrderingFixture::start(true);
    let port = fixture.handle.completion_port();
    let live_scope = CancellationToken::new();
    assert_eq!(
        poll_once(
            Box::pin(port.send_stream(
                fixture.owner,
                item(fixture.generation, "outbox failure"),
                &live_scope
            ))
            .as_mut()
        ),
        Poll::Ready(Ok(()))
    );
    let result = poll_once(fixture.task.as_mut());
    drop(fixture.task);

    assert_eq!(result, Poll::Ready(Err(OwnerTaskError::ExecutorStopped)));
    assert_eq!(
        *fixture.nested_send.borrow(),
        Some(Poll::Ready(Ok(()))),
        "a nested send cannot wait on the owner’s outbox effect"
    );
}
