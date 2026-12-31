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
        "Private bearer [redacted]"
    );
    rig.finish().await;
}

#[tokio::test]
async fn failure_text_is_single_line_and_bounded_at_a_character_boundary() {
    let message = format!("limit\n{}", "é".repeat(300));
    let (_, notice) = failed_turn(vec![], json!({"message":message})).await;
    assert_eq!(notice, format!("limit {}", "é".repeat(189)));
}

// Verbatim error.message values reported by codex-cli 0.179.0.
#[tokio::test]
async fn failed_turn_keeps_the_codex_reason_and_removes_provider_links() {
    for (message, expected) in [
        (
            "You’ve hit your usage limit. Upgrade to Pro (https://chatgpt.com/explore/pro), visit https://chatgpt.com/settings/usage to purchase more credits or try again at Dec 31st, 2029 7:00 PM.",
            "You’ve hit your usage limit. Upgrade to Pro ([url]), visit [url] to purchase more credits or try again at Dec 31st, 2029 7:00 PM.",
        ),
        (
            "You’ve hit your usage limit. Upgrade to Plus to continue using Codex (https://chatgpt.com/explore/plus), or try again at Dec 31st, 2029 7:00 PM.",
            "You’ve hit your usage limit. Upgrade to Plus to continue using Codex ([url]), or try again at Dec 31st, 2029 7:00 PM.",
        ),
        (
            "To use Codex with your ChatGPT plan, upgrade to Plus: https://chatgpt.com/explore/plus.",
            "To use Codex with your ChatGPT plan, upgrade to Plus: [url].",
        ),
        (
            "unexpected status 401 Unauthorized: Your session has expired. Sign in again., url: http://127.0.0.1:64356/v1/responses",
            "unexpected status 401 Unauthorized: Your session has expired. Sign in again., url: [url]",
        ),
        (
            "unexpected status 403 Forbidden: Workspace is disabled, url: http://127.0.0.1:64356/v1/responses",
            "unexpected status 403 Forbidden: Workspace is disabled, url: [url]",
        ),
        (
            "unexpected status 404 Not Found: The model gpt-5.5 does not exist or you do not have access to it., url: http://127.0.0.1:64356/v1/responses",
            "unexpected status 404 Not Found: The model gpt-5.5 does not exist or you do not have access to it., url: [url]",
        ),
        (
            "{\"error\":{\"message\":\"Model gpt-5.5 is no longer available\",\"type\":\"invalid_request_error\"}}",
            "Model gpt-5.5 is no longer available",
        ),
    ] {
        let (_, notice) = failed_turn(vec![], json!({"message":message})).await;
        assert_eq!(notice, expected);
    }
}

#[tokio::test]
async fn credential_markers_inside_ordinary_words_do_not_hide_the_diagnostic() {
    for message in [
        "task-42 failed on disk-0",
        "Authorization failed. Missing data: retry later.",
        "Metadata: token count exceeded. Check password settings.",
        "éSk-123 and xeyJhbGci.a.b are identifiers",
    ] {
        let (_, notice) = failed_turn(vec![], json!({"message":message})).await;
        assert_eq!(notice, message);
    }
}

#[tokio::test]
async fn credentials_are_removed_in_place_without_consuming_the_next_reason() {
    for (input, expected) in [
        ("Bearer tok123", "Bearer [redacted]"),
        ("bAsIc dXNlcjpwYXNz", "bAsIc [redacted]"),
        ("sk-proj-secret123", "[redacted]"),
        ("(sk-proj-secret123)", "([redacted])"),
        ("eyJhbGciOiJub25lIn0.eyJpZCI6MX0.c2ln", "[redacted]"),
        ("token=abc123", "token=[redacted]"),
        ("api_key: supersecret", "api_key: [redacted]"),
        (r#"password="hunter2""#, r#"password="[redacted]""#),
        ("Cookie: sid=xyz", "Cookie: [redacted]"),
        ("Cookie: sid=xyz; pref=abc", "Cookie: [redacted]"),
        (r#"Cookie: sid=abc;pref="two words""#, "Cookie: [redacted]"),
        (r#"Cookie: sid="abc def"; pref=abc"#, "Cookie: [redacted]"),
        (
            r#"token=abc,password="two words""#,
            r#"token=[redacted],password="[redacted]""#,
        ),
        (
            "token: https://example.test/?t=abc&n=def",
            "token: [redacted]",
        ),
        ("data:text/plain;base64,c2VjcmV0", "[url]"),
        ("wss://host.test/path?key=abc&n=1;token=def", "[url]"),
        ("ws://[::1]:4000/path#abc", "[url]"),
        ("custom+app://user:pass@site.test:1000/a", "[url]"),
        ("(app-v1.2://host/path?k=abc)", "([url])"),
        ("Authorization: Bearer tok123", "Authorization: [redacted]"),
        ("api-key = 'one two'", "api-key = '[redacted]'"),
        ("API KEY: abc", "API KEY: [redacted]"),
        (r#""secret": "abc\"def""#, r#""secret": "[redacted]""#),
        ("oauth_token=q", "oauth_token=[redacted]"),
        ("ACCESS_TOKEN : q", "ACCESS_TOKEN : [redacted]"),
        ("auth_token=q", "auth_token=[redacted]"),
    ] {
        let report = notification(&format!("Denied ({input}), sign in again."));
        let (_, notice) = failed_turn(vec![report], Value::Null).await;
        assert_eq!(notice, format!("Denied ({expected}), sign in again."));
    }
    let message = "sk-first: bearer one, Basic two, sk-three, token=four. Retry.";
    let (_, notice) = failed_turn(vec![], json!({"message":message})).await;
    assert_eq!(
        notice,
        "[redacted]: bearer [redacted], Basic [redacted], [redacted], token=[redacted]. Retry."
    );
}

#[tokio::test]
async fn normalization_and_redaction_precede_the_utf8_byte_limit() {
    let message = " \0to\0ken=\tvalue\none\u{2028}two\u{2029}three\r";
    let (_, notice) = failed_turn(vec![], json!({"message":message})).await;
    assert_eq!(notice, "token= [redacted] one two three");

    let message = format!("{}🙂", "a-".repeat(191));
    let (_, notice) = failed_turn(vec![], json!({"message":message})).await;
    assert_eq!(notice, "a-".repeat(191));

    let prefix = format!("{} ", "é".repeat(190));
    for sensitive in [
        "https://host.test/query?key=private",
        "Bearer secret",
        "sk-secret",
        "eyJh.Yg.Yw",
    ] {
        let message = format!("{prefix}{sensitive}");
        let (_, notice) = failed_turn(vec![], json!({"message":message})).await;
        assert_eq!(notice, prefix.trim_end());
    }
    let message = format!("Denied https://host.test/{} retry later", "x".repeat(500));
    let (_, notice) = failed_turn(vec![], json!({"message":message})).await;
    assert_eq!(notice, "Denied [url] retry later");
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
