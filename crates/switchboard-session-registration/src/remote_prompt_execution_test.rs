use super::*;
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

// Repeating a durable operation must never dispatch fresh work.
struct NoDispatch;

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
    fn load(&self, _: SessionRef) -> RuntimeFuture<'_, bool> {
        panic!("unexpected load")
    }
    fn submit(
        &self,
        _: ConversationPromptRequest,
    ) -> RuntimeFuture<'_, Result<ConversationOperationSubmission, ConversationOperationFailure>>
    {
        panic!("duplicate submission")
    }
    fn wait(
        &self,
        _: OperationId,
    ) -> RuntimeFuture<'_, Result<Output, ConversationOperationFailure>> {
        panic!("unexpected wait")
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
    RemoteSessionRuntime::new(
        Default::default(),
        std::sync::Arc::new(NoDispatch),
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
