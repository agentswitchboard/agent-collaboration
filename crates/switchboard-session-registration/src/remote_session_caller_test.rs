//! Use real enrollment, credential unsealing and the call lane. The peer controls each reply.
use super::*;
use crate::registration_fixture::{RegistrationFixture, parent};
use central_link_protocol::{
    CentralCall, CentralCallReply,
    session_remote_ops_rpc::{DeliverRemotePromptOutcome, DeliverRemotePromptOutcomeReply},
};
use fleet_rpc::Envelope;
use std::{cell::Cell, future::poll_fn, pin::pin, task::Poll};

async fn caller() -> (RegistrationFixture, ProviderSessionRegistration) {
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    fixture
        .save_parent_credential(&registrar, None, "claude-local", false)
        .await;
    (fixture, registrar)
}

fn input(text: String) -> RemotePromptInput {
    RemotePromptInput {
        target: SessionRef {
            machine_id: "019f0000-0000-7000-8000-000000009981".parse().unwrap(),
            session_id: "worker".parse().unwrap(),
        },
        operation_id: "019f0000-0000-7000-8000-000000009982"
            .to_owned()
            .try_into()
            .unwrap(),
        text: text.try_into().unwrap(),
        effort: None,
        delivery: MessageDelivery::Auto,
    }
}

#[tokio::test]
async fn an_accepted_prompt_catches_up_once_per_new_connection_and_never_polls() {
    let (mut fixture, registrar) = caller().await;
    let prompt = input("follow up".to_owned());
    let operation_id: SessionOperationId = prompt.operation_id.as_str().parse().unwrap();
    let target = prompt.target.clone();
    let session = parent();
    let mut pending =
        pin!(registrar.prompt_remote_session(&session, prompt, Duration::from_secs(300)));
    let sent = Cell::new(0);
    for attempt in 1..=3 {
        if attempt != 1 {
            fixture.disconnect();
            fixture.connect();
        }
        let accepted = tokio::sync::Notify::new();
        let reply = |call: &CentralCall| {
            let CentralCall::PromptRemoteSession(request) = call else {
                panic!("only a prompt may be sent")
            };
            assert_eq!(request.body.operation_id, operation_id);
            assert_eq!(request.body.target_session_id, target.session_id);
            sent.set(sent.get() + 1);
            accepted.notify_one();
            CentralCallReply::PromptRemoteSession(Envelope {
                target: request.target.clone(),
                body: Submission::Accepted {
                    operation_id: operation_id.clone(),
                },
            })
        };
        tokio::select! {
            biased;
            ()=accepted.notified()=>{},
            result=fixture.drive(&mut pending,reply)=>panic!("early settlement: {result:?}")
        }
        let mut wait = pin!(fixture.drive(&mut pending, reply));
        assert!(
            poll_fn(|cx| Poll::Ready(wait.as_mut().poll(cx)))
                .await
                .is_pending()
        );
        fixture.clock.advance(Duration::from_secs(35)).unwrap();
        assert!(
            poll_fn(|cx| Poll::Ready(wait.as_mut().poll(cx)))
                .await
                .is_pending()
        );
        assert_eq!(sent.get(), attempt);
    }
    let pushed = registrar
        .prompt_waiters
        .lock()
        .await
        .deliver(DeliverRemotePromptOutcome {
            operation_id,
            target,
            outcome: Outcome::Steered {
                turn_approver: Some("active".into()),
            },
        });
    assert_eq!(pushed, DeliverRemotePromptOutcomeReply::Delivered {});
    assert!(
        matches!(pending.await,Ok(RemotePromptResult::RemoteSteered{turn_approver:Some(actor),..}) if actor=="active")
    );
}

#[tokio::test]
async fn a_missing_stage_reuploads_exactly_once_and_never_changes_the_prompt() {
    let (fixture, registrar) = caller().await;
    let text = format!(
        "{}🦁{}",
        "a".repeat(REMOTE_PROMPT_PART_MAX_BYTES - 1),
        "x".repeat(150_000)
    );
    let mut staged = String::new();
    let mut submissions = 0;
    let outcome = fixture
        .drive(
            registrar.prompt_remote_session(
                &parent(),
                input(text.clone()),
                Duration::from_secs(300),
            ),
            |call| match call {
                CentralCall::StageRemotePromptPart(request) => {
                    assert_eq!(request.body.offset as usize, staged.len());
                    assert_eq!(request.body.sha512, digest(&text));
                    staged.push_str(request.body.chunk.as_str());
                    CentralCallReply::StageRemotePromptPart(Envelope {
                        target: request.target.clone(),
                        body: StagePromptPartReply::Staged {},
                    })
                }
                CentralCall::PromptRemoteSession(request) => {
                    assert_eq!(staged, text);
                    staged.clear();
                    submissions += 1;
                    assert!(submissions <= 2);
                    CentralCallReply::PromptRemoteSession(Envelope {
                        target: request.target.clone(),
                        body: Submission::Refused {
                            reason: Refusal::StagedPromptMissing {},
                        },
                    })
                }
                _ => panic!("unexpected call"),
            },
        )
        .await;
    assert_eq!(submissions, 2);
    assert!(matches!(
        outcome,
        Err(Error::PromptRefused {
            reason: Refusal::StagedPromptMissing {}
        })
    ));
}

#[tokio::test]
async fn lost_target_answer_retries_only_the_same_id_and_preserves_pending_at_deadline() {
    for settles in [true, false] {
        let (fixture, registrar) = caller().await;
        let session = parent();
        let prompt = input("one turn".into());
        let id = prompt.operation_id.clone();
        let target = prompt.target.clone();
        let mut submissions = 0;
        let result = fixture
            .drive(
                registrar.prompt_remote_session(&session, prompt, Duration::from_secs(90)),
                |call| {
                    let CentralCall::PromptRemoteSession(request) = call else {
                        panic!("unexpected call")
                    };
                    assert_eq!(request.body.operation_id.as_str(), id.as_str());
                    assert_eq!(request.body.target_session_id, target.session_id);
                    submissions += 1;
                    assert!(submissions <= 3);
                    let body = if submissions == 3 && settles {
                        Submission::Settled {
                            outcome: Outcome::Steered {
                                turn_approver: None,
                            },
                        }
                    } else {
                        if submissions == 3 {
                            fixture.clock.advance(Duration::from_secs(90)).unwrap();
                        }
                        Submission::Refused {
                            reason: Refusal::Unavailable {},
                        }
                    };
                    CentralCallReply::PromptRemoteSession(Envelope {
                        target: request.target.clone(),
                        body,
                    })
                },
            )
            .await
            .unwrap();
        assert_eq!(submissions, 3);
        if settles {
            assert!(
                matches!(result, RemotePromptResult::RemoteSteered{operation_id,..} if operation_id==id)
            );
        } else {
            assert!(
                matches!(result,RemotePromptResult::RemotePending{target:pending,operation_id} if pending==target && operation_id==id)
            );
        }
    }
}

#[tokio::test]
async fn accepted_prompt_survives_failed_catch_up_until_push_or_original_deadline() {
    for refusal in [
        Some(Refusal::MachineOffline {}),
        Some(Refusal::Unavailable {}),
        None,
    ] {
        for push in [true, false] {
            let (mut fixture, registrar) = caller().await;
            let session = parent();
            let prompt = input("accepted turn".into());
            let id = prompt.operation_id.clone();
            let target = prompt.target.clone();
            let mut turn =
                pin!(registrar.prompt_remote_session(&session, prompt, Duration::from_secs(90)));
            let calls = Cell::new(0);
            let answered = tokio::sync::Notify::new();
            let reply = |call: &CentralCall| {
                let CentralCall::PromptRemoteSession(request) = call else {
                    panic!("unexpected call")
                };
                assert_eq!(request.body.operation_id.as_str(), id.as_str());
                calls.set(calls.get() + 1);
                assert!(calls.get() <= 2);
                answered.notify_one();
                CentralCallReply::PromptRemoteSession(Envelope {
                    target: request.target.clone(),
                    body: if calls.get() == 1 {
                        Submission::Accepted {
                            operation_id: request.body.operation_id.clone(),
                        }
                    } else {
                        Submission::Refused {
                            reason: refusal.clone().unwrap(),
                        }
                    },
                })
            };
            tokio::select! {biased;
                ()=answered.notified()=>{},
                early=fixture.drive(&mut turn,reply)=>panic!("premature {early:?}"),
            }
            assert!(
                poll_fn(|cx| Poll::Ready(turn.as_mut().poll(cx)))
                    .await
                    .is_pending()
            );
            fixture.clock.advance(Duration::from_secs(35)).unwrap();
            fixture.disconnect();
            fixture.connect();
            if refusal.is_some() {
                tokio::select! {biased;
                    ()=answered.notified()=>{},
                    early=fixture.drive(&mut turn,reply)=>panic!("premature {early:?}"),
                }
            } else {
                // Queue catch-up on the new lane, then retire it before a write.
                assert!(
                    poll_fn(|cx| Poll::Ready(turn.as_mut().poll(cx)))
                        .await
                        .is_pending()
                );
                fixture.disconnect();
            }
            {
                let mut pending = pin!(fixture.drive(&mut turn, reply));
                assert!(
                    poll_fn(|cx| Poll::Ready(pending.as_mut().poll(cx)))
                        .await
                        .is_pending()
                );
                fixture.clock.advance(Duration::from_secs(54)).unwrap();
                assert!(
                    poll_fn(|cx| Poll::Ready(pending.as_mut().poll(cx)))
                        .await
                        .is_pending()
                );
            }
            assert_eq!(calls.get(), if refusal.is_some() { 2 } else { 1 });
            if push {
                let delivered =
                    registrar
                        .prompt_waiters
                        .lock()
                        .await
                        .deliver(DeliverRemotePromptOutcome {
                            target,
                            operation_id: id.as_str().parse().unwrap(),
                            outcome: Outcome::Steered {
                                turn_approver: None,
                            },
                        });
                assert_eq!(delivered, DeliverRemotePromptOutcomeReply::Delivered {});
                assert!(
                    matches!(turn.await.unwrap(),RemotePromptResult::RemoteSteered{operation_id,..} if operation_id==id)
                );
            } else {
                fixture.clock.advance(Duration::from_secs(1)).unwrap();
                assert!(
                    matches!(turn.await.unwrap(),RemotePromptResult::RemotePending{target:pending,operation_id} if pending==target && operation_id==id)
                );
            }
        }
    }
}

#[tokio::test]
async fn offline_before_any_dispatch_is_still_a_definite_refusal() {
    let (fixture, registrar) = caller().await;
    let reply = fixture
        .drive(
            registrar.prompt_remote_session(
                &parent(),
                input("offline".into()),
                Duration::from_secs(90),
            ),
            |call| {
                let CentralCall::PromptRemoteSession(request) = call else {
                    panic!("unexpected call")
                };
                CentralCallReply::PromptRemoteSession(Envelope {
                    target: request.target.clone(),
                    body: Submission::Refused {
                        reason: Refusal::MachineOffline {},
                    },
                })
            },
        )
        .await;
    assert!(matches!(
        reply,
        Err(Error::PromptRefused {
            reason: Refusal::MachineOffline {}
        })
    ));
}

#[tokio::test]
async fn a_push_can_settle_while_the_same_id_retry_has_no_answer() {
    let (fixture, registrar) = caller().await;
    let session = parent();
    let prompt = input("answer already pushed".into());
    let id = prompt.operation_id.clone();
    let target = prompt.target.clone();
    let mut turn = pin!(registrar.prompt_remote_session(&session, prompt, Duration::from_secs(90)));
    let attempted = tokio::sync::Notify::new();
    tokio::select! {
        biased;
        () = attempted.notified() => {},
        early = fixture.drive(&mut turn, |call| {
            let CentralCall::PromptRemoteSession(request) = call else {panic!("unexpected call")};
            assert_eq!(request.body.operation_id.as_str(),id.as_str());
            attempted.notify_one();
            CentralCallReply::PromptRemoteSession(Envelope {
                target: request.target.clone(),
                body: Submission::Refused { reason: Refusal::Unavailable {} },
            })
        }) => panic!("premature {early:?}"),
    }
    // Queue the retry without answering it. A push from the original
    // execution must complete this turn without another tick of the clock.
    assert!(
        poll_fn(|cx| Poll::Ready(turn.as_mut().poll(cx)))
            .await
            .is_pending()
    );
    let delivered = registrar
        .prompt_waiters
        .lock()
        .await
        .deliver(DeliverRemotePromptOutcome {
            target,
            operation_id: id.as_str().parse().unwrap(),
            outcome: Outcome::Steered {
                turn_approver: None,
            },
        });
    assert_eq!(delivered, DeliverRemotePromptOutcomeReply::Delivered {});
    let result = poll_fn(|cx| Poll::Ready(turn.as_mut().poll(cx))).await;
    assert!(
        matches!(result,Poll::Ready(Ok(RemotePromptResult::RemoteSteered{operation_id,..})) if operation_id==id)
    );
}

fn completed_first_part(call: &CentralCall) -> CentralCallReply {
    let CentralCall::PromptRemoteSession(request) = call else {
        panic!("expected a prompt submission")
    };
    let offset = u32::try_from(REMOTE_PROMPT_PART_MAX_BYTES).unwrap();
    CentralCallReply::PromptRemoteSession(Envelope {
        target: request.target.clone(),
        body: Submission::Settled {
            outcome: Outcome::Completed {
                stop_reason: "endTurn".into(),
                first_chunk: "x".repeat(REMOTE_PROMPT_PART_MAX_BYTES).try_into().unwrap(),
                total_bytes: offset + 1,
                next_offset: Some(offset),
            },
        },
    })
}

#[tokio::test]
async fn multipart_read_preserves_the_operation_only_for_transient_refusals() {
    for reason in [
        Refusal::MachineOffline {},
        Refusal::Unavailable {},
        Refusal::OperationConflict {},
    ] {
        let (fixture, registrar) = caller().await;
        let prompt = input("finished turn".into());
        let target = prompt.target.clone();
        let operation_id = prompt.operation_id.clone();
        let mut reads = 0;
        let result = fixture
            .drive(
                registrar.prompt_remote_session(&parent(), prompt, Duration::from_secs(90)),
                |call| {
                    let CentralCall::ReadRemotePromptPart(read) = call else {
                        return completed_first_part(call);
                    };
                    reads += 1;
                    assert_eq!(read.body.offset as usize, REMOTE_PROMPT_PART_MAX_BYTES);
                    assert_eq!(read.body.operation_id.as_str(), operation_id.as_str());
                    assert_eq!(read.body.target_machine_id, target.machine_id);
                    assert_eq!(read.body.target_session_id, target.session_id);
                    CentralCallReply::ReadRemotePromptPart(Envelope {
                        target: read.target.clone(),
                        body: ReadPromptPartReply::Refused {
                            reason: reason.clone(),
                        },
                    })
                },
            )
            .await;
        assert_eq!(reads, 1);
        if matches!(reason, Refusal::OperationConflict {}) {
            assert!(matches!(
                result,
                Err(Error::PromptRefused {
                    reason: Refusal::OperationConflict {}
                })
            ));
        } else {
            assert!(
                matches!(&result, Ok(RemotePromptResult::RemotePending {
                target: pending, operation_id: id
            }) if pending == &target && id == &operation_id),
                "{reason:?}: {result:?}"
            );
        }
    }
}

#[tokio::test]
async fn multipart_link_loss_before_submission_while_queued_or_after_write_returns_pending() {
    #[derive(Clone, Copy, Debug)]
    enum DropAt {
        BeforeRead,
        Queued,
        Written,
    }

    for at in [DropAt::BeforeRead, DropAt::Queued, DropAt::Written] {
        let (fixture, registrar) = caller().await;
        let session = parent();
        let prompt = input("finished turn".into());
        let target = prompt.target.clone();
        let operation_id = prompt.operation_id.clone();
        let mut turn =
            pin!(registrar.prompt_remote_session(&session, prompt, Duration::from_secs(90)));
        let settled = tokio::sync::Notify::new();
        tokio::select! {
            biased;
            () = settled.notified() => {},
            early = fixture.drive(&mut turn, |call| {
                settled.notify_one();
                completed_first_part(call)
            }) => panic!("missing part read: {early:?}"),
        }
        match at {
            DropAt::BeforeRead => {}
            DropAt::Queued => {
                assert!(
                    poll_fn(|cx| Poll::Ready(turn.as_mut().poll(cx)))
                        .await
                        .is_pending()
                );
            }
            DropAt::Written => {
                let written = tokio::sync::Notify::new();
                tokio::select! {
                    biased;
                    () = written.notified() => {},
                    early = fixture.drive(&mut turn, |call| {
                        let CentralCall::ReadRemotePromptPart(read) = call else {
                            panic!("expected a later part")
                        };
                        assert_eq!(read.body.operation_id.as_str(),operation_id.as_str());
                        assert_eq!(read.body.offset as usize,REMOTE_PROMPT_PART_MAX_BYTES);
                        written.notify_one();
                        // The lane ignores a reply for another RPC, leaving the
                        // flushed part read unanswered when the link retires.
                        CentralCallReply::PromptRemoteSession(Envelope {
                            target:read.target.clone(),
                            body:Submission::Accepted{operation_id:read.body.operation_id.clone()},
                        })
                    }) => panic!("unexpected part result: {early:?}"),
                }
            }
        }
        fixture.disconnect();
        let result = turn.await;
        assert!(
            matches!(&result, Ok(RemotePromptResult::RemotePending {
            target: pending, operation_id: id
        }) if pending == &target && id == &operation_id),
            "{at:?}: {result:?}"
        );
    }
}
