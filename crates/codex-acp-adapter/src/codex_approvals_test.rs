use super::*;

#[path = "orphan_drain_test.rs"]
mod orphan_drain;
use approval_request_protocol::{DecidedBy, HolderEnding, OfferedOptionId};
use switchboard_approval_ports::{
    ApprovalAsk, ApprovalHarnessPort, CustodyApprovalValues, LocalApprovalRefusal, MacWaitEnded,
    ProviderAskEnding, ReplyHandleUnavailable, ReplyHandoverKind, ReplyKind, ReplySubmissionKind,
    ReplyableStopCause, WaitReleaseKind, approval_value_builders,
};

const THREAD: &str = "019f0000-0000-7000-8000-00000000a001";
const TURN: &str = "019f0000-0000-7000-8000-00000000a002";

struct Custody {
    values: CustodyApprovalValues,
    harness: Arc<CodexApprovalHarness>,
    asks: Mutex<Vec<WaitingRequestId>>,
    ended: Mutex<Vec<MacWaitCause>>,
}

impl Custody {
    fn answer(&self, wait: &WaitingRequestId) -> ReplySubmissionKind {
        let ending = ProviderAskEnding::ProviderApproval {
            ending: HolderEnding::Decided {
                by: DecidedBy::Person {
                    person_id: THREAD.parse().unwrap(),
                },
                answer: OfferedOptionId::new(1).unwrap(),
            },
        };
        self.harness
            .submit_started_reply(
                self.values
                    .started_reply_submission(wait.clone(), ReplyKind::CentralEnding(ending)),
            )
            .kind()
    }
}

impl ApprovalCustodyPort for Custody {
    fn admit_ask(&self, ask: ApprovalAsk) {
        assert_eq!(ask.scope().turn_id().as_str(), TURN);
        self.asks
            .lock()
            .unwrap()
            .push(ask.waiting_request().clone());
    }
    fn wait_ended(&self, event: MacWaitEnded) {
        let (wait, cause) = event.into_parts();
        self.ended.lock().unwrap().push(cause);
        if cause == MacWaitCause::TurnStopRequested {
            let submission = self.values.started_reply_submission(
                wait,
                ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitStopped(
                    ReplyableStopCause::TurnStopped,
                )),
            );
            assert_eq!(
                self.harness.submit_started_reply(submission).kind(),
                ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection)
            );
        } else {
            self.harness
                .revoke_wait_binding(self.values.revoke_wait_binding(wait.clone()));
            assert_eq!(
                self.harness
                    .release_unstarted_wait(self.values.release_unstarted_wait(wait))
                    .kind(),
                WaitReleaseKind::ReleasedWithoutReply
            );
        }
    }
    fn reply_handle_unavailable(&self, _: ReplyHandleUnavailable) {
        panic!("unexpected handle loss");
    }
}

fn fixture() -> (CodexTurn, Arc<Custody>) {
    let (values, custody_values, owner) = approval_value_builders();
    let harness = Arc::new(CodexApprovalHarness::new(Arc::new(values)));
    let custody = Arc::new(Custody {
        values: custody_values,
        harness: harness.clone(),
        asks: Mutex::default(),
        ended: Mutex::default(),
    });
    let register = harness.clone();
    let registry = CodexApprovals::default();
    let clock = Arc::new(router_clock::ManualClock::new(
        "2030-01-01T10:00:00Z".parse().unwrap(),
    ));
    registry
        .attach(
            serde_json::from_value(json!({"serviceId":THREAD,"endpointId":"codex-local"})).unwrap(),
            CodexApprovalAttachment::new(
                harness,
                custody.clone(),
                clock,
                move |_, thread, _| {
                    register.register_binding(
                        thread,
                        owner.allocate_session_binding(THREAD.parse().unwrap()),
                    )
                },
                |_, _, _| {},
            ),
        )
        .unwrap();
    let generation = serde_json::from_value(json!({"serviceEpoch":THREAD,"generation":1})).unwrap();
    (
        registry.accept_turn(&generation, THREAD, TURN).unwrap(),
        custody,
    )
}

fn ask(reader: &mut CodexTurn, id: Value, command: &str) -> CodexAdmission {
    let callback = json!({"id":id,"method":"item/commandExecution/requestApproval","params":{"threadId":reader.key.thread,"turnId":reader.key.turn,"itemId":"call","command":command}});
    reader.admit(&callback)
}

fn waiting(reader: &mut CodexTurn, id: Value) -> WaitingRequestId {
    let CodexAdmission::Waiting(wait) = ask(reader, id, "echo ok") else {
        panic!("expected an admitted wait")
    };
    wait
}

#[test]
fn typed_ids_and_reverse_answers_stay_paired_across_replay_and_stop() {
    let (mut reader, custody) = fixture();
    let one = waiting(&mut reader, json!(1));
    let two = waiting(&mut reader, json!("1"));
    assert_ne!(one, two);
    assert_eq!(
        ask(&mut reader, json!(1), "echo ok"),
        CodexAdmission::Replay(one.clone())
    );
    assert_eq!(
        ask(&mut reader, json!(1), "different"),
        CodexAdmission::Denied("Codex request content changed")
    );
    assert_eq!(custody.asks.lock().unwrap().len(), 2);
    let sent = ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection);
    assert_eq!(custody.answer(&two), sent);
    assert_eq!(custody.answer(&one), sent);
    reader.stop();
    for id in [json!("1"), json!(1)] {
        let reply = reader.replies.try_recv().unwrap();
        assert_eq!(reply.id, id);
        assert_eq!(reply.result, Ok(json!({"decision":"accept"})));
    }
    assert_eq!(
        custody.answer(&one),
        ReplySubmissionKind::SlotGoneBeforeSubmission
    );
    assert!(reader.replies.try_recv().is_err());
    assert!(custody.ended.lock().unwrap().is_empty());
}

#[test]
fn supervisor_handoff_preserves_the_attached_turn_and_refuses_subsequent_turns() {
    let (mut current, custody) = fixture();
    let registry = current.registry.clone();
    let generation = serde_json::from_value(json!({"serviceEpoch":THREAD,"generation":1})).unwrap();
    let wait = waiting(&mut current, json!(1));
    registry
        .set_supervisor_owned_guard(Arc::new(|thread| thread == THREAD))
        .unwrap();
    assert!(registry.has_live_turn(THREAD, TURN));
    assert!(!registry.has_live_turn(THREAD, "other"));
    assert!(!registry.has_live_turn("other", TURN));
    assert!(registry.accept_turn(&generation, THREAD, "next").is_none());
    assert!(registry.accept_turn(&generation, "other", TURN).is_some());
    assert_eq!(
        custody.answer(&wait),
        ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection)
    );
    assert_eq!(current.try_reply().unwrap().id, json!(1));
    current.completed();
    assert!(!registry.has_live_turn(THREAD, TURN));
    assert!(registry.accept_turn(&generation, THREAD, TURN).is_none());
}

#[test]
fn a_second_observer_recognizes_the_same_wait_without_gaining_a_writer() {
    let (mut reader, custody) = fixture();
    let wait = waiting(&mut reader, json!(74));
    let other = reader.registry.clone();
    let generation = serde_json::from_value(json!({"serviceEpoch":THREAD,"generation":1})).unwrap();
    let mut request = json!({"method":"item/commandExecution/requestApproval","id":74,
        "params":{"command":"echo ok","itemId":"call","turnId":TURN,"threadId":THREAD}});
    assert!(other.accept_turn(&generation, THREAD, TURN).is_none());
    assert_eq!(
        other.replay(&generation, &request),
        CodexAdmission::Replay(wait.clone())
    );
    let different = serde_json::from_value(json!({"serviceEpoch":THREAD,"generation":2})).unwrap();
    assert_eq!(
        other.replay(&different, &request),
        CodexAdmission::Unrelated
    );
    request["params"]["command"] = json!("different");
    assert_eq!(
        other.replay(&generation, &request),
        CodexAdmission::Denied("Codex request content changed")
    );
    assert_eq!(custody.asks.lock().unwrap().len(), 1);
    assert_eq!(
        custody.answer(&wait),
        ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection)
    );
    assert_eq!(reader.replies.try_recv().unwrap().id, json!(74));
    reader.stop();
    assert!(reader.replies.try_recv().is_err());
    assert!(custody.ended.lock().unwrap().is_empty());
}

#[test]
fn closed_connection_and_revoked_slot_cannot_claim_handover() {
    let (mut reader, custody) = fixture();
    let one = waiting(&mut reader, json!(1));
    let two = waiting(&mut reader, json!(2));
    custody
        .harness
        .revoke_wait_binding(custody.values.revoke_wait_binding(one.clone()));
    assert_eq!(
        custody.answer(&one),
        ReplySubmissionKind::SlotGoneBeforeSubmission
    );
    assert_eq!(
        custody
            .harness
            .release_unstarted_wait(custody.values.release_unstarted_wait(one))
            .kind(),
        WaitReleaseKind::ReleasedWithoutReply
    );
    reader.replies.close();
    assert_eq!(
        custody.answer(&two),
        ReplySubmissionKind::Handover(ReplyHandoverKind::NotHandedOver)
    );
}

#[test]
fn invalid_turn_and_missing_attachment_refuse_without_minting_a_wait() {
    let generation = serde_json::from_value(json!({"serviceEpoch":THREAD,"generation":1})).unwrap();
    let (reader, custody) = fixture();
    let mut invalid = reader
        .registry
        .accept_turn(&generation, THREAD, "invalid")
        .unwrap();
    let mut detached = CodexApprovals::default()
        .accept_turn(&generation, THREAD, TURN)
        .unwrap();
    for turn in [&mut invalid, &mut detached] {
        assert_eq!(
            ask(turn, json!(1), "echo ok"),
            CodexAdmission::Denied("Approval turn is not bound")
        );
    }
    assert!(custody.asks.lock().unwrap().is_empty());
}

#[test]
fn an_older_generation_cannot_keep_or_recreate_an_orphan_marker() {
    let registry = CodexApprovals::default();
    let first = serde_json::from_value(json!({"serviceEpoch":THREAD,"generation":1})).unwrap();
    let next = serde_json::from_value(json!({"serviceEpoch":THREAD,"generation":2})).unwrap();
    registry.generation_started(&first);
    let mut reader = registry.accept_turn(&first, THREAD, TURN).unwrap();
    let mut late = registry.accept_turn(&first, "other", TURN).unwrap();
    reader.connection_lost();
    assert!(matches!(
        registry.readers().get(&reader.key),
        Some(Reader::Orphaned)
    ));
    registry.generation_started(&next);
    late.connection_lost();
    assert!(registry.readers().is_empty());
    let mut current = registry.accept_turn(&next, THREAD, TURN).unwrap();
    current.connection_lost();
    assert!(registry.claim_drain(&current.key));
    assert!(!registry.claim_drain(&reader.key));
}

#[test]
fn generated_order_of_ask_answer_stop_resolution_and_loss_has_one_outcome() {
    use hegel::generators as gs;
    let mut counts = [0_u64; 5];
    let mut outcomes = [0_u64; 4];
    hegel::Hegel::new(|case| {
        let (mut reader, custody) = fixture();
        let mut active = true;
        let mut asked = false;
        let mut awaiting = false;
        let mut handle = None;
        let mut expected_end = None;
        for _ in 0..case.draw(gs::integers::<usize>().min_value(8).max_value(24)) {
            // Asking is likelier: only an open ask can be answered, stopped, resolved or lost.
            let action = [0, 0, 1, 2, 3, 4][case.draw(gs::integers::<usize>().max_value(5))];
            counts[action] += 1;
            let mut expected = None;
            match action {
                0 => {
                    let admission = ask(&mut reader, json!(4), "echo ok");
                    if !active {
                        assert_eq!(
                            admission,
                            CodexAdmission::Denied("Approval turn has stopped")
                        );
                    } else if asked {
                        assert_eq!(admission, CodexAdmission::Replay(handle.clone().unwrap()));
                    } else {
                        let CodexAdmission::Waiting(wait) = admission else {
                            panic!("first ask missing")
                        };
                        handle = Some(wait);
                        asked = true;
                        awaiting = true;
                    }
                }
                1 => {
                    if let Some(wait) = &handle {
                        let actual = custody.answer(wait);
                        if awaiting {
                            assert_eq!(
                                actual,
                                ReplySubmissionKind::Handover(
                                    ReplyHandoverKind::HandedToConnection
                                )
                            );
                            awaiting = false;
                            expected = Some(Ok(json!({"decision":"accept"})));
                            outcomes[0] += 1;
                        } else {
                            assert_eq!(actual, ReplySubmissionKind::SlotGoneBeforeSubmission);
                        }
                    }
                }
                2 => {
                    reader.stop();
                    active = false;
                    if awaiting {
                        awaiting = false;
                        expected = Some(Err("Approval wait stopped"));
                        expected_end = Some(MacWaitCause::TurnStopRequested);
                        outcomes[1] += 1;
                    }
                }
                3 => {
                    reader.resolved(&json!(4));
                    if awaiting {
                        awaiting = false;
                        expected_end = Some(MacWaitCause::AgentAskWithdrawn);
                        outcomes[2] += 1;
                    }
                }
                _ => {
                    reader.connection_lost();
                    active = false;
                    if awaiting {
                        awaiting = false;
                        expected_end = Some(MacWaitCause::AgentConnectionLost);
                        outcomes[3] += 1;
                    }
                }
            }
            if let Some(decision) = expected {
                let reply = reader.replies.try_recv().unwrap();
                assert_eq!(reply.id, json!(4));
                assert_eq!(reply.result, decision);
            }
            assert!(reader.replies.try_recv().is_err());
            assert_eq!(custody.asks.lock().unwrap().len(), usize::from(asked));
            assert_eq!(
                custody.ended.lock().unwrap().as_slice(),
                expected_end.as_slice()
            );
            assert_eq!(custody.harness.slots().len(), usize::from(awaiting));
        }
    })
    .settings(hegel::Settings::new().test_cases(512).database(None))
    .run();
    eprintln!(
        "ask/answer/stop/resolved/loss={counts:?}, winners answer/stop/resolved/loss={outcomes:?}"
    );
    assert!(counts.into_iter().chain(outcomes).all(|n| n > 0));
}
