use super::{
    Answer, ConversationOperationFailure, ConversationPromptRequest, Effect, MessageContent,
    MessageDelivery, MessageText, NativeAnswer, OperationId, Output, PromptSession,
    ProviderIdentity, ProviderOperationAdmission, ProviderOperationAdmissionResult,
    ProviderOperationKind, ProviderPromptStopReason, Reconciliation, Refusal,
    RemoteOutputUnavailable, RemotePromptDelivery, RemotePromptOutcome, RemoteSessionRuntime,
    RemoteSessionStanding, Reply, ReportRemotePromptOutcome, ReportRemotePromptOutcomeReply,
    SessionRef, Settlement, report_outcome,
};
use crate::registration_fixture::{CHILD_ID, PARENT_ID, RegistrationFixture};
use crate::remote_session_runtime::{RemoteHarnessPort, RuntimeFuture};
use central_link_protocol::{CentralCall, CentralCallReply};
use collaboration_protocol::{
    CodexGeneration, ConversationBindingIdentity, ConversationOperationSubmission,
};
use fleet_rpc::Envelope;
use std::{future::poll_fn, pin::pin, task::Poll, time::Duration};

#[tokio::test]
async fn disconnected_target_pushes_once_on_the_next_registered_link_without_polling() {
    let mut fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    let admitted = fixture.link();
    let report = ReportRemotePromptOutcome {
        operation_id: CHILD_ID.parse().unwrap(),
        target_session_id: "worker".parse().unwrap(),
        caller_central_session_id: PARENT_ID.parse().unwrap(),
        outcome: RemotePromptOutcome::Steered {
            turn_approver: None,
        },
    };
    fixture.disconnect();
    let checkpoint = fixture.clock.wait_checkpoint();
    let mut sending = pin!(report_outcome(&registrar, &admitted, &report));
    assert!(
        poll_fn(|cx| Poll::Ready(sending.as_mut().poll(cx)))
            .await
            .is_pending()
    );
    fixture.clock.advance(Duration::from_secs(3600)).unwrap();
    assert!(
        poll_fn(|cx| Poll::Ready(sending.as_mut().poll(cx)))
            .await
            .is_pending()
    );
    assert_eq!(fixture.clock.wait_checkpoint(), checkpoint);
    fixture.connect();
    let mut attempts = 0;
    assert!(
        fixture
            .drive(&mut sending, |call| {
                let CentralCall::ReportRemotePromptOutcome(request) = call else {
                    panic!("expected settlement")
                };
                assert_eq!(request.body, report);
                attempts += 1;
                CentralCallReply::ReportRemotePromptOutcome(Envelope {
                    target: request.target.clone(),
                    body: ReportRemotePromptOutcomeReply::Delivered {},
                })
            })
            .await
    );
    assert_eq!(attempts, 1);
}

// Repeating a durable operation must never dispatch fresh work. Only `settles` allows one prompt,
// and is how that prompt ends.
#[derive(Default)]
struct NoDispatch {
    load_error: Option<String>,
    settles: Option<Settlement>,
}

impl RemoteHarnessPort for NoDispatch {
    fn retire(&self, _: SessionRef) -> RuntimeFuture<'_, ()> {
        panic!("unexpected retirement")
    }
    fn close_reversible(&self, _: SessionRef) -> RuntimeFuture<'_, ()> {
        panic!("unexpected close")
    }
    fn reopen(&self, _: SessionRef) -> RuntimeFuture<'_, ()> {
        panic!("unexpected reopen")
    }
    fn load(&self, _: SessionRef) -> RuntimeFuture<'_, Result<(), String>> {
        if let Some(reason) = &self.load_error {
            return Box::pin(std::future::ready(Err(reason.clone())));
        }
        assert!(self.settles.is_some(), "unexpected load");
        Box::pin(std::future::ready(Ok(())))
    }
    fn submit(
        &self,
        request: ConversationPromptRequest,
    ) -> RuntimeFuture<'_, Result<ConversationOperationSubmission, ConversationOperationFailure>>
    {
        assert!(self.settles.is_some(), "duplicate submission");
        let submission = serde_json::from_value(serde_json::json!({
            "admission": "admitted",
            "operation": {
                "operationId": request.operation_id,
                "operation": "conversationPrompt",
                "binding": {
                    "kind": "codexAcp",
                    "endpoint": request.target.endpoint,
                    "listenerPath": "/fixture/acp.sock",
                    "generation": {"serviceEpoch": PARENT_ID, "generation": 1},
                },
                "target": request.target,
                "stage": "admitted",
                "effect": "none",
                "reconciliation": "unresolved",
                "admittedAt": "2026-12-28T00:00:00.000Z",
            }
        }))
        .unwrap();
        Box::pin(std::future::ready(Ok(submission)))
    }
    fn wait(
        &self,
        _: OperationId,
    ) -> RuntimeFuture<'_, Result<Output, ConversationOperationFailure>> {
        let settlement = self.settles.clone().expect("unexpected wait");
        Box::pin(std::future::ready(Ok(Output::Available { settlement })))
    }
    fn native_binding(&self, _: &SessionRef) -> Option<ConversationBindingIdentity> {
        panic!("unexpected native binding")
    }
    fn native_prompt(
        &self,
        _: SessionRef,
        _: MessageText,
        _: Option<String>,
    ) -> RuntimeFuture<'_, NativeAnswer> {
        panic!("duplicate native prompt")
    }
}

fn fresh_runtime() -> RemoteSessionRuntime {
    runtime_over(NoDispatch::default())
}

fn runtime_over(harness: NoDispatch) -> RemoteSessionRuntime {
    RemoteSessionRuntime::new(
        Default::default(),
        std::sync::Arc::new(harness),
        tokio_util::task::TaskTracker::new(),
        tokio_util::sync::CancellationToken::new(),
    )
}

#[tokio::test]
async fn durable_repeat_distinguishes_eviction_from_restart() {
    use central_link_protocol::session_remote_ops_rpc::RemotePromptPayload;
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    let runtime = fresh_runtime();
    let mut target = crate::registration_fixture::session_ref("worker");
    target.endpoint.endpoint_id = "codex-local".to_owned().try_into().unwrap();
    let operation = OperationId::try_from(CHILD_ID.to_owned()).unwrap();
    let request = PromptSession {
        caller_central_session_id: PARENT_ID.parse().unwrap(),
        target_session_id: "worker".parse().unwrap(),
        target_standing: RemoteSessionStanding::Active,
        operation_id: CHILD_ID.parse().unwrap(),
        payload: RemotePromptPayload::Inline {
            text: "hello".to_owned().try_into().unwrap(),
        },
        effort: None,
        delivery: RemotePromptDelivery::Auto,
    };
    let now = registrar.now_ms();
    let admission = ProviderOperationAdmission {
        operation_id: operation.clone(),
        operation_kind: ProviderOperationKind::ConversationPrompt,
        binding: ConversationBindingIdentity::CodexAcp {
            endpoint: target.endpoint.clone(),
            listener_path: "/fixture/acp.sock".to_owned().try_into().unwrap(),
            generation: CodexGeneration {
                service_epoch: PARENT_ID.to_owned().try_into().unwrap(),
                generation: 1_u64.try_into().unwrap(),
            },
        },
        admitted_at_ms: now,
    };
    {
        let mut store = registrar.store.lock().await;
        assert!(matches!(
            store
                .admit_with_target(admission, Some(&target), Some(now), None, || true)
                .await
                .unwrap(),
            Some(ProviderOperationAdmissionResult::Admitted(_))
        ));
        store
            .record_terminal(
                &operation,
                Effect::Applied,
                Reconciliation::Confirmed,
                Some(ProviderPromptStopReason::EndTurn),
                now,
            )
            .await
            .unwrap();
    }
    {
        let mut prompts = runtime.prompts.lock().await;
        prompts.start(&request, true);
        prompts
            .settle(
                &request.operation_id,
                Answer::Completed {
                    stop_reason: "completed".into(),
                    text: "saved answer".into(),
                },
            )
            .unwrap();
        prompts.delivered(&request.operation_id);
        for index in 1..=256 {
            let later = PromptSession {
                operation_id: format!("019f0000-0000-7000-8000-10000000{index:04x}")
                    .parse()
                    .unwrap(),
                ..request.clone()
            };
            prompts.start(&later, true);
            prompts
                .settle(&later.operation_id, Answer::Unknown)
                .unwrap();
        }
    }
    let unavailable = |reason| {
        Ok(Reply::Settled {
            outcome: RemotePromptOutcome::OutputUnavailable { reason },
        })
    };
    assert_eq!(
        runtime
            .admit_prompt(&registrar, &fixture.link(), request.clone())
            .await,
        unavailable(RemoteOutputUnavailable::NotRetained)
    );
    drop(runtime);
    drop(registrar);
    let reopened = fixture.open_registrar().await;
    assert_eq!(
        fresh_runtime()
            .admit_prompt(&reopened, &fixture.link(), request)
            .await,
        unavailable(RemoteOutputUnavailable::HostRestarted)
    );
}

/// Central's answers name no turn that a steer started. The asking Mac hears that the steer
/// arrived, as before, and not that its outcome is unknown.
#[tokio::test]
async fn a_steer_that_started_a_turn_on_this_mac_is_no_unknown_outcome_for_the_other() {
    let target: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint": {
            "serviceId": "019f0000-0000-7000-8000-000000000001",
            "endpointId": "claude-local"
        },
        "sessionId": "steered"
    }))
    .unwrap();
    let requester = ProviderIdentity::try_human("central-session:asker".to_owned()).unwrap();
    let runtime = runtime_over(NoDispatch {
        load_error: None,
        settles: Some(Settlement::SteerStartedTurn {
            target: target.clone(),
            turn_id: "019f0000-0000-7000-8000-000000000007"
                .to_owned()
                .try_into()
                .unwrap(),
        }),
    });
    let operation = OperationId::generate();
    let id = operation.as_str().parse().unwrap();

    let answer = runtime
        .run_provider(
            ConversationPromptRequest {
                operation_id: operation,
                target,
                input_id: None,
                generation: None,
                requested_by: requester.clone(),
                approver: requester,
                prompt: MessageContent::HumanUser {
                    text: "steer".to_owned().try_into().unwrap(),
                },
                delivery: MessageDelivery::Steer,
            },
            &id,
            None,
        )
        .await;

    assert!(matches!(
        answer,
        Answer::Completed { stop_reason, text } if stop_reason == "startedFromSteer" && text.is_empty()
    ));
}

#[tokio::test]
async fn recover_only_the_original_callers_reply_after_eviction_and_reopen() {
    use central_link_protocol::session_remote_ops_rpc::{
        REMOTE_PROMPT_PART_MAX_BYTES, ReadPromptPart, ReadPromptPartReply, RemotePromptPayload,
    };
    use switchboard_session_log::{SessionLogEventPayload as Event, TurnEndOutcome};
    use switchboard_session_payloads::{
        AssistantBody, BoundedText, FirstSeenAtMs, GroupPlace, Item, ItemBody, ItemOrder, TurnId,
    };
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    let target = crate::registration_fixture::parent();
    let root = tempfile::tempdir().unwrap();
    let writer = switchboard_session_events::SessionLogWriter::open_running_for_test(
        &root
            .path()
            .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
        fixture.clock.clone(),
    )
    .await
    .unwrap();
    let runtime = fresh_runtime().with_reply_log(std::sync::Arc::new(SessionLogRemoteReplyPort(
        writer.clone(),
    )));
    let operation = OperationId::try_from(CHILD_ID.to_owned()).unwrap();
    let request = PromptSession {
        caller_central_session_id: crate::registration_fixture::OTHER_ID.parse().unwrap(),
        target_session_id: "lead".parse().unwrap(),
        target_standing: RemoteSessionStanding::Active,
        operation_id: CHILD_ID.parse().unwrap(),
        payload: RemotePromptPayload::Inline {
            text: "hello".to_owned().try_into().unwrap(),
        },
        effort: None,
        delivery: RemotePromptDelivery::Auto,
    };
    let now = registrar.now_ms();
    let admission = ProviderOperationAdmission {
        operation_id: operation.clone(),
        operation_kind: ProviderOperationKind::ConversationPrompt,
        binding: serde_json::from_value(serde_json::json!({
            "kind": "externalProvider",
            "binding": {
                "endpoint": {
                    "endpointId": "claude-local",
                    "serviceId": String::from(target.endpoint.service_id.clone()),
                },
                "bindingId": "historical-claude-binding",
                "runtime": {
                    "provider": "claudeCode",
                    "runtimeName": "historical-provider",
                    "runtimeVersion": "2.4.1",
                },
                "transport": "stdioAcp",
                "generation": {
                    "serviceEpoch": "019abcde-f001-7a23-8b45-6789abcdef21",
                    "generation": 7,
                },
                "capabilities": [{
                    "name": "prompt",
                    "status": "supported",
                    "evidence": "advertised",
                }],
            },
        }))
        .unwrap(),
        admitted_at_ms: now,
    };
    {
        let mut store = registrar.store.lock().await;
        assert!(matches!(
            store
                .admit_with_target(admission, Some(&target), Some(now), None, || true)
                .await
                .unwrap(),
            Some(ProviderOperationAdmissionResult::Admitted(_))
        ));
        store
            .bind_remote_prompt(
                &operation,
                &target,
                &request.caller_central_session_id,
                None,
            )
            .await
            .unwrap();
        store
            .record_terminal(
                &operation,
                Effect::Applied,
                Reconciliation::Confirmed,
                Some(ProviderPromptStopReason::EndTurn),
                now,
            )
            .await
            .unwrap();
    }

    let text = "a".repeat(REMOTE_PROMPT_PART_MAX_BYTES) + "✅";
    let key = switchboard_session_events::session_log_key(
        &ProviderIdentity::session_to_board(&target).unwrap(),
    );
    let turn: TurnId = "original-turn".parse().unwrap();
    let mut start = writer.new_event(Event::TurnStarted {
        turn_id: turn.clone(),
    });
    start.context.agent_turn_id = Some("original-input".to_owned());
    let item = Item {
        id: "response".parse().unwrap(),
        turn: Some(turn.clone()),
        order: ItemOrder::from(1),
        first_seen_at_ms: FirstSeenAtMs::try_from(1).unwrap(),
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group".parse().unwrap(),
                order: ItemOrder::from(1),
            },
            body: AssistantBody::Message {
                text: BoundedText::whole(text.clone()),
            },
        },
    };
    let events = vec![
        start,
        writer.new_event(Event::ItemFinished { item }),
        writer.new_event(Event::TurnEnded {
            turn_id: turn,
            outcome: TurnEndOutcome::Ended,
        }),
    ];
    writer
        .commit_events(
            key.clone(),
            Some(switchboard_session_log::SessionLogSessionInput {
                session_key: key,
                agent_kind: None,
                agent_session_id: None,
            }),
            events,
        )
        .await
        .unwrap();
    runtime
        .save_reply_location(
            &registrar,
            &target,
            &operation,
            &request.caller_central_session_id,
            "original-input",
            &text,
        )
        .await;
    {
        let mut prompts = runtime.prompts.lock().await;
        prompts.start(&request, true);
        prompts
            .settle(
                &request.operation_id,
                Answer::Completed {
                    stop_reason: "completed".into(),
                    text: text.clone(),
                },
            )
            .unwrap();
        prompts.delivered(&request.operation_id);
        for index in 1..=257 {
            let later = PromptSession {
                operation_id: format!("019f0000-0000-7000-8000-10000000{index:04x}")
                    .parse()
                    .unwrap(),
                ..request.clone()
            };
            prompts.start(&later, true);
            prompts
                .settle(&later.operation_id, Answer::Unknown)
                .unwrap();
        }
    }

    assert!(
        runtime
            .prompts
            .lock()
            .await
            .was_evicted(&request.operation_id)
    );
    drop(registrar);
    let reopened = fixture.open_registrar().await;
    for runtime in [
        runtime,
        fresh_runtime().with_reply_log(std::sync::Arc::new(SessionLogRemoteReplyPort(
            writer.clone(),
        ))),
    ] {
        let reply = runtime
            .admit_prompt(&reopened, &fixture.link(), request.clone())
            .await
            .unwrap();
        let Reply::Settled {
            outcome:
                RemotePromptOutcome::Completed {
                    first_chunk,
                    next_offset: Some(offset),
                    ..
                },
        } = reply
        else {
            panic!("missing first part")
        };
        let mut part = ReadPromptPart {
            operation_id: request.operation_id.clone(),
            caller_central_session_id: request.caller_central_session_id.clone(),
            offset,
        };
        let ReadPromptPartReply::Part {
            chunk,
            next_offset: None,
            ..
        } = runtime.saved_part(&reopened, &part).await
        else {
            panic!("missing tail")
        };
        assert_eq!(first_chunk.as_str().to_owned() + chunk.as_str(), text);
        part.caller_central_session_id = PARENT_ID.parse().unwrap();
        assert!(matches!(
            runtime.saved_part(&reopened, &part).await,
            ReadPromptPartReply::Refused { .. }
        ));
        assert!(matches!(
            runtime
                .admit_prompt(
                    &reopened,
                    &fixture.link(),
                    PromptSession {
                        caller_central_session_id: part.caller_central_session_id,
                        ..request.clone()
                    }
                )
                .await,
            Err(Refusal::OperationConflict {})
        ));
    }
}

struct SessionLogRemoteReplyPort(std::sync::Arc<switchboard_session_events::SessionLogWriter>);
impl crate::remote_session_runtime::RemoteReplyLogPort for SessionLogRemoteReplyPort {
    fn locate<'a>(
        &'a self,
        target: &'a collaboration_protocol::SessionRef,
        input: &'a str,
    ) -> crate::remote_session_runtime::RuntimeFuture<'a, Option<(uuid::Uuid, String)>> {
        Box::pin(async move {
            let board = collaboration_protocol::ProviderIdentity::session_to_board(target).ok()?;
            if String::from(target.endpoint.endpoint_id.clone()) == "codex-local" {
                let head = self
                    .0
                    .saved_head(&switchboard_session_events::session_log_key(&board))
                    .await
                    .ok()??;
                return Some((head.history_id.as_str().parse().ok()?, input.to_owned()));
            }
            let (history, turn) = self
                .0
                .turn_for_input(&switchboard_session_events::session_log_key(&board), input)
                .await
                .ok()??;
            Some((history.as_str().parse().ok()?, turn.as_str().to_owned()))
        })
    }
    fn read<'a>(
        &'a self,
        target: &'a collaboration_protocol::SessionRef,
        history: uuid::Uuid,
        turn: &'a str,
    ) -> crate::remote_session_runtime::RuntimeFuture<'a, Option<String>> {
        Box::pin(async move {
            let board = collaboration_protocol::ProviderIdentity::session_to_board(target).ok()?;
            let history =
                switchboard_session_log::SessionLogHistoryId::from_wire(&history.to_string())?;
            self.0
                .turn_assistant_reply_text(
                    &switchboard_session_events::session_log_key(&board),
                    &history,
                    &turn.parse().ok()?,
                )
                .await
                .ok()?
        })
    }
}

#[tokio::test]
async fn failed_load_returns_the_specific_reason_without_dispatch() {
    for reason in [
        "the provider did not answer the restore in time, so retry this session",
        "the provider no longer knows this session, so start a new session with the same setup",
        "the provider failed while restoring this session, so retry it",
        "This session is open in another window or terminal. Close it there and try again.",
        "The Router could not prepare the local session. Try again.",
    ] {
        let requester = ProviderIdentity::try_human("central-session:asker".to_owned()).unwrap();
        let runtime = runtime_over(NoDispatch {
            load_error: Some(reason.into()),
            settles: None,
        });
        let operation = OperationId::try_from(CHILD_ID.to_owned()).unwrap();
        let id = operation.as_str().parse().unwrap();
        let answer = runtime
            .run_provider(
                ConversationPromptRequest {
                    operation_id: operation,
                    target: crate::registration_fixture::parent(),
                    input_id: None,
                    generation: None,
                    requested_by: requester.clone(),
                    approver: requester,
                    prompt: MessageContent::HumanUser {
                        text: "continue".to_owned().try_into().unwrap(),
                    },
                    delivery: MessageDelivery::Auto,
                },
                &id,
                None,
            )
            .await;
        assert!(matches!(answer, Answer::Failed(detail) if detail == reason));
    }
}
