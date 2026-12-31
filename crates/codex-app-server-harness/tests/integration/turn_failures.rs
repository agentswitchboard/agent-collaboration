//! Failure and interruption on the public run binding, ordered by replies and socket frames.
use super::{fixture::receipt, wire_fixture::*};
use serde_json::{Value, json};
use session_event_model::{DraftItemBody, SourceItemKey, TypedItemFact};
use switchboard_harness_contracts::{
    AuthorizationTarget, CancelDrainStart, CancelDrainWait, DispatchResult, ExactTurn,
    HarnessContent, LifecycleFact, ProviderWireFailureKind, ReplyAdmission, SessionObservation,
    StopReason, StreamTurn, TransportRun, TurnMembership, WireOutcome, WorkReply,
};
use switchboard_session_payloads::SessionBody;

fn take_notice(rig: &mut Rig, expected: StreamTurn) -> String {
    let mut notices = Vec::new();
    while let Ok(event) = rig.observations.try_recv() {
        if let LifecycleFact::StreamFlush {
            run,
            turn,
            observations,
        } = event
        {
            for observation in observations {
                if let SessionObservation::Item(TypedItemFact::Drafted {
                    correlation,
                    body: DraftItemBody::Session(SessionBody::Notice { text }),
                }) = observation
                {
                    assert_eq!(run, generation());
                    assert_eq!(turn, expected);
                    assert_eq!(
                        correlation.source_key,
                        SourceItemKey::AgentNamed(format!("{}/turn-error", native()))
                    );
                    notices.push(text);
                }
            }
        }
    }
    assert_eq!(
        notices.len(),
        1,
        "a failed turn emits one diagnostic before settling"
    );
    notices.pop().unwrap()
}

async fn failed_turn(reports: Vec<Value>, error: Value) -> (i64, String) {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let finished = rig.offer(1, false);
    peer.answer("turn/start", json!({"turn":active()})).await;
    for report in reports {
        peer.send(report).await;
    }
    peer.send(json!({"method":"turn/completed","params":{
        "threadId":thread(),"turn":{"id":native(),"status":"failed","items":[],"error":error}
    }}))
    .await;
    let WorkReply::Dispatch(DispatchResult::PromptFailed {
        authorization,
        failure,
    }) = finished.await.unwrap()
    else {
        panic!("an explicit failed turn must return PromptFailed");
    };
    assert_eq!(authorization, auth(1, AuthorizationTarget::NewTurn));
    assert_eq!(failure.kind, ProviderWireFailureKind::Rejected);
    assert!(!failure.definitely_no_effect());
    let notice = take_notice(&mut rig, StreamTurn::Observed(Some(turn())));
    rig.finish().await;
    (failure.code, notice)
}

fn notification(message: &str) -> Value {
    json!({"method":"error","params":{
        "threadId":thread(),"turnId":native(),"willRetry":false,"error":{"message":message}
    }})
}

#[tokio::test]
async fn failed_turn_prefers_its_terminal_error_over_the_previous_notification() {
    let message = json!({"error":{"message":"The usage limit has been reached (probe)","type":"invalid_request_error"}});
    let result = failed_turn(
        vec![notification("Authentication failed")],
        json!({"message":message.to_string(),"codexErrorInfo":{"httpConnectionFailed":{"httpStatusCode":429}}}),
    ).await;
    assert_eq!(
        result,
        (429, "The usage limit has been reached (probe)".into())
    );
}

#[tokio::test]
async fn only_the_last_non_retrying_error_on_the_same_thread_and_turn_can_explain_failure() {
    let mut retry = notification("Rate limit reached");
    retry["params"]["willRetry"] = json!(true);
    let mut other_thread = notification("Quota exceeded");
    other_thread["params"]["threadId"] = json!("another thread");
    let mut other_turn = notification("Quota exceeded");
    other_turn["params"]["turnId"] = json!("another turn");
    let mut last = notification("Authentication failed");
    last["params"]["error"]["codexErrorInfo"] =
        json!({"responseStreamDisconnected":{"httpStatusCode":401}});
    let result = failed_turn(
        vec![
            notification("Quota exceeded"),
            last,
            retry,
            other_thread,
            other_turn,
        ],
        Value::Null,
    )
    .await;
    assert_eq!(result, (401, "Authentication failed".into()));
}

#[tokio::test]
async fn failed_status_alone_is_a_definite_provider_failure() {
    assert_eq!(
        failed_turn(Vec::new(), Value::Null).await,
        (-32000, "Codex turn failed".into())
    );
}

#[tokio::test]
async fn a_quota_error_after_a_tool_started_cannot_promise_no_effect() {
    let started = json!({"method":"item/started","params":{
        "threadId":thread(),"turnId":native(),
        "item":{"id":"tool","type":"commandExecution","command":"pwd","status":"inProgress"}
    }});
    let result = failed_turn(vec![started], json!({"message":"Quota exhausted"})).await;
    assert_eq!(result, (-32000, "Quota exhausted".into()));
}

#[tokio::test]
async fn an_observed_turn_gets_the_same_sanitized_notice_without_a_router_prompt() {
    let mut rig = Rig::new();
    let mut peer = rig.load_running().await;
    peer.send(notification("Private bearer sample")).await;
    let mut failed = completion();
    failed["params"]["turn"]["status"] = json!("failed");
    peer.send(failed).await;
    peer.fence().await;
    assert_eq!(
        take_notice(&mut rig, StreamTurn::Observed(None)),
        "[sensitive diagnostic withheld]"
    );
    rig.finish().await;
}

#[tokio::test]
async fn failure_text_is_single_line_and_bounded_at_a_character_boundary() {
    let message = format!("limit\n{}", "é".repeat(300));
    let (_, notice) = failed_turn(vec![], json!({"message":message})).await;
    assert_eq!(notice, format!("limit {}", "é".repeat(189)));
}

#[tokio::test]
async fn interrupt_after_compact_ack_waits_for_the_native_id_then_interrupts_once() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let run = TransportRun {
        incarnation: owner().incarnation,
        generation: generation(),
    };
    rig.binding.set_scope(TurnMembership::Provisional {
        run: run.generation,
        turn: turn(),
    });
    let lease = rig
        .binding
        .install_approval_lease_before_offer(ExactTurn { run, turn: turn() }, ())
        .unwrap();
    let compact = auth(1, AuthorizationTarget::NewTurn);
    let (reply, finished) = receipt();
    rig.binding
        .offer_prompt(
            compact.clone(),
            turn(),
            HarnessContent::Compaction(&[]),
            reply,
        )
        .unwrap();
    assert_eq!(
        rig.binding.hand_over(&compact, &mut || true),
        Ok(DispatchResult::Taken(compact.clone()))
    );
    let params = peer.answer("thread/compact/start", json!({})).await;
    assert_eq!(params["threadId"], thread());
    peer.fence().await;

    let cancel = auth(2, AuthorizationTarget::ExistingTurn { turn: turn() });
    let (reply, drained) = receipt();
    let mut slot = Some(reply);
    assert_eq!(
        rig.binding.begin_cancel(
            cancel.clone(),
            &mut || ReplyAdmission::Reserved(slot.take().unwrap()),
            Box::pin(std::future::pending())
        ),
        CancelDrainStart::Waiting
    );
    assert_eq!(
        drained.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::CancelDrainFinished(cancel.clone()))
    );
    assert!(matches!(
        rig.binding.send_cancel(cancel, CancelDrainWait::Drained),
        DispatchResult::CancelTaken { .. }
    ));
    // The steer uses the same FIFO as the interrupt. Its reply proves both
    // were consumed before the server supplied a native turn ID.
    assert!(matches!(
        rig.offer(3, true).await.unwrap(),
        WorkReply::Dispatch(DispatchResult::SteerNeedsPrompt(_))
    ));
    peer.send(json!({"method":"turn/started","params":{"threadId":thread(),"turn":active()}}))
        .await;
    // The marker makes a missing interrupt fail at the next read rather than hang.
    peer.send(
        json!({"id":"after-start","method":"unknown/request","params":{"threadId":thread()}}),
    )
    .await;
    let interrupt = peer.answer("turn/interrupt", json!({})).await;
    assert_eq!(interrupt["threadId"], thread());
    assert_eq!(interrupt["turnId"], native());
    assert_eq!(peer.receive().await["id"], "after-start");
    let mut ended = completion();
    ended["params"]["turn"]["status"] = json!("interrupted");
    peer.send(ended).await;
    assert!(
        matches!(finished.await.unwrap(), WorkReply::Dispatch(DispatchResult::PromptFinished{
        authorization, outcome: WireOutcome::Confirmed(reply)
    }) if authorization == compact && reply.stop_reason == StopReason::Cancelled)
    );
    drop(lease);
    rig.finish().await;
}
