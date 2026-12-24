//! `approvals/DEL-15` V13 (R48–R50) through the real path: a live parent on Mac A, its
//! delegate child raised on real Tokio Central, Mac A's real link, Hop 1 MCP listener,
//! `ApprovalOperations`, `ApprovalCoordinator` and session-proof owner. Central's reply to a
//! committed write is held past the Mac's budget, so the omitted-id write comes back as a
//! lost write naming the UUIDv7 it was sent with; that id then recovers the exact first
//! answer while Central retains it (written 24h - 1ms ago) and is evaluated afresh once it is
//! not (24h, or 24h + 1ms). The retained row is aged in Central's store, so Central's own
//! lookup decides the boundary while the live link and the one clock stay put.
#![expect(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "Joined E2E cases fail at the unexpected boundary."
)]

use std::time::Duration;

use chrono::TimeDelta;
use fleet_runtime::PausePoint;
use serde_json::{Value, json};
use workspace_ids::ApprovalRequestId;

use super::fixture::TwoMacRemoteCreateStack;
use super::parent_approval_support::{
    ChildHolder, ToolAnswer, age_retained_operation, coordination, parent_proof, request_log_size,
    request_state, retained_operation, text,
};

/// Just inside, exactly at, and just past Central's 24-hour retention of an answered write.
pub(super) fn retained_age() -> TimeDelta {
    TimeDelta::hours(24) - TimeDelta::milliseconds(1)
}
pub(super) fn expired_age() -> TimeDelta {
    TimeDelta::hours(24)
}
pub(super) fn long_expired_age() -> TimeDelta {
    TimeDelta::hours(24) + TimeDelta::milliseconds(1)
}

const PARENT_OPERATION: &str = "019a0000-0000-7000-8000-00000000d151";
const OFFER_TITLE: &str = "Approve the provider request";
const SUPPLIED_OPERATION: &str = "019a0000-0000-7000-8000-00000000d152";
const HIDDEN_REQUEST: &str = "019a0000-0000-7000-8000-00000000d1ff";

fn decide(request: &str, operation_id: Option<&str>) -> Value {
    let mut arguments =
        json!({"requestId": request, "answer": {"kind": "approval", "optionId": 1}});
    if let Some(operation_id) = operation_id {
        arguments["operationId"] = json!(operation_id);
    }
    arguments
}

/// Sends `arguments` to `tool` while Central's reply waits after its commit, then lets the
/// Mac's 30-second budget run out: the caller gets the lost write and its operation id.
pub(super) async fn write_with_reply_held(
    stack: &TwoMacRemoteCreateStack,
    bearer: &str,
    tool: &str,
    arguments: Value,
) -> String {
    write_with_reply_held_until(stack, bearer, tool, arguments, std::future::ready(())).await
}

async fn decide_with_reply_held(
    stack: &TwoMacRemoteCreateStack,
    bearer: &str,
    holder: &mut ChildHolder,
    request: &ApprovalRequestId,
) -> String {
    // The holder's five-second delivery budget shares the Mac's clock.
    let receive_ending = async {
        let ending = holder.take_ending().await;
        assert_eq!(ending.request_id(), request);
        let ending = serde_json::to_value(ending.into_ending()).unwrap();
        assert_eq!(ending["kind"], "decided", "{ending}");
    };
    write_with_reply_held_until(
        stack,
        bearer,
        "approval_decide",
        decide(request.as_str(), None),
        receive_ending,
    )
    .await
}

async fn write_with_reply_held_until(
    stack: &TwoMacRemoteCreateStack,
    bearer: &str,
    tool: &str,
    arguments: Value,
    before_timeout: impl Future<Output = ()>,
) -> String {
    let central = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap();
    let mut held = central
        .runtime()
        .pause_points()
        .hold_central(PausePoint::BeforeParentApprovalReply);
    let control = async {
        held.until_held().await;
        before_timeout.await;
        stack.clock.advance(Duration::from_secs(30)).unwrap();
        held
    };
    let (lost, held) = tokio::join!(coordination(stack, Some(bearer), tool, arguments), control);
    let refused = lost.refused().clone();
    // Central answers late, after the Mac stopped waiting.
    held.release();
    assert_eq!(refused["kind"], "answerLost", "{refused}");
    assert_eq!(refused["reason"]["kind"], "write", "{refused}");
    let operation_id = refused["reason"]["operationId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        uuid::Uuid::parse_str(&operation_id)
            .unwrap()
            .get_version_num(),
        7,
        "{operation_id}"
    );
    operation_id
}

fn assert_no_credentials(answers: &[&ToolAnswer], bearer: &str, secret: &str) {
    for answer in answers {
        assert!(!answer.raw().contains(bearer), "bearer echoed: {answer:?}");
        assert!(!answer.raw().contains(secret), "session secret echoed");
    }
}

#[tokio::test]
async fn a_delegates_request_reaches_the_live_parent_id_only_and_its_lost_decide_commits_once() {
    // Arrange: a live parent on Mac A and its delegate child, held on another machine.
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (parent, parent_central, bearer) = stack
        .mac_a
        .start_operator_session(
            PARENT_OPERATION,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let proof = parent_proof(&stack, &parent).await;
    assert_eq!(proof.central_session_id, parent_central);
    let parent_local = String::from(parent.session_id.clone());
    assert_ne!(parent_central.as_str(), parent_local);
    let mut holder = ChildHolder::open(&stack).await;
    let child = holder.delegate_of(&stack, &proof.central_session_id).await;

    // Act: the child asks; Central tells the parent.
    let request = holder.raise(&child, 1).await;
    let prompt = tap.next().await;

    // Assert (R52, R53): the idle parent's own run got one prompt naming only the id.
    assert_eq!(prompt.session_id, parent_local);
    assert!(prompt.text.contains(request.as_str()), "{}", prompt.text);
    assert!(!prompt.text.contains(OFFER_TITLE), "{}", prompt.text);
    prompt.release().await;

    // Act / Assert (R50): the parent lists and reads it as itself.
    let page = coordination(&stack, Some(&bearer), "approval_list", json!({})).await;
    let listed = page.returned();
    assert_eq!(listed["kind"], "page", "{listed}");
    assert_eq!(listed["next"], Value::Null, "{listed}");
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{listed}");
    assert_eq!(items[0]["requestId"], request.as_str());
    let read = coordination(
        &stack,
        Some(&bearer),
        "approval_read",
        json!({"requestId": request}),
    )
    .await;
    assert_eq!(read.returned()["kind"], "request", "{read:?}");

    // Act (R48): an omitted-id decide whose reply Central holds after committing.
    let operation_id = decide_with_reply_held(&stack, &bearer, &mut holder, &request).await;

    // Assert: Central committed exactly that write, once.
    let retained = retained_operation(&stack, &operation_id).await;
    assert_eq!(retained.len(), 1, "{retained:?}");
    assert_eq!(request_state(&stack, &request).await[0][0], text("ended"));

    // Act / Assert: the minted id recovers the first answer while Central retains it, leaving
    // Central's retained row byte for byte as it was.
    let retained = age_retained_operation(&stack, &operation_id, retained_age()).await;
    let recovered = coordination(
        &stack,
        Some(&bearer),
        "approval_decide",
        decide(request.as_str(), Some(&operation_id)),
    )
    .await;
    assert_eq!(
        recovered.returned()["kind"],
        "savedDecision",
        "{recovered:?}"
    );
    assert_eq!(retained_operation(&stack, &operation_id).await, retained);

    // Act / Assert: written exactly 24 hours ago the id is no longer retained; the same
    // intent is answered afresh by the request's standing ending, with no second decision.
    age_retained_operation(&stack, &operation_id, expired_age()).await;
    let fresh = coordination(
        &stack,
        Some(&bearer),
        "approval_decide",
        decide(request.as_str(), Some(&operation_id)),
    )
    .await;
    assert_eq!(fresh.returned()["kind"], "alreadyDecided", "{fresh:?}");
    assert_eq!(request_state(&stack, &request).await[0][0], text("ended"));

    let secret = proof.secret.expose_secret().to_owned();
    assert_no_credentials(&[&page, &read, &recovered, &fresh], &bearer, &secret);
    drop(holder);
    stack.close().await;
}

#[tokio::test]
async fn every_refusal_stage_is_distinct_and_a_reused_id_with_a_new_intent_conflicts() {
    // Arrange
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (parent, _, bearer) = stack
        .mac_a
        .start_operator_session(
            PARENT_OPERATION,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let proof = parent_proof(&stack, &parent).await;
    let mut holder = ChildHolder::open(&stack).await;
    let child = holder.delegate_of(&stack, &proof.central_session_id).await;
    let first = holder.raise(&child, 1).await;
    tap.next().await.release().await;
    let log_before = request_log_size(&stack).await;

    // Act / Assert (R49): the Hop 1 gate refuses before any lookup or Central call.
    let bearerless = coordination(&stack, None, "approval_list", json!({})).await;
    assert_eq!(bearerless.gate_refusal()["kind"], "authenticationRequired");
    let forged = coordination(
        &stack,
        Some(&format!("sb_mcp_{}", "0".repeat(64))),
        "approval_list",
        json!({}),
    )
    .await;
    assert!(matches!(forged, ToolAnswer::Http(401)), "{forged:?}");
    let spoofed = coordination(
        &stack,
        Some(&bearer),
        "approval_list",
        json!({"callerSessionId": "someone-else"}),
    )
    .await;
    assert_eq!(
        spoofed.gate_refusal()["kind"],
        "callerMismatch",
        "{spoofed:?}"
    );
    assert_eq!(request_log_size(&stack).await, log_before);

    // Act / Assert (R50): a request the parent cannot see answers like a missing one.
    let hidden = coordination(
        &stack,
        Some(&bearer),
        "approval_read",
        json!({"requestId": HIDDEN_REQUEST}),
    )
    .await;
    assert_eq!(hidden.returned()["kind"], "notVisible", "{hidden:?}");

    // Act / Assert: the parent passes the request on under its own id, then reuses that id
    // for a different intent on a second visible request: Central refuses the conflict and
    // keeps its retained answer unchanged.
    let passed = coordination(
        &stack,
        Some(&bearer),
        "approval_pass_on",
        json!({"requestId": first, "operationId": SUPPLIED_OPERATION}),
    )
    .await;
    assert_eq!(passed.returned()["kind"], "passedOn", "{passed:?}");
    let retained = retained_operation(&stack, SUPPLIED_OPERATION).await;
    let second = holder.raise(&child, 2).await;
    tap.next().await.release().await;
    let conflicting = coordination(
        &stack,
        Some(&bearer),
        "approval_pass_on",
        json!({"requestId": second, "operationId": SUPPLIED_OPERATION}),
    )
    .await;
    assert_eq!(
        conflicting.returned()["kind"],
        "operationConflict",
        "{conflicting:?}"
    );
    assert_eq!(
        retained_operation(&stack, SUPPLIED_OPERATION).await,
        retained
    );

    // Act / Assert (R48): a lost omitted-id pass-on recovers its first answer just before
    // 24 hours; a lost decide is evaluated afresh after 24 hours.
    let passing = write_with_reply_held(
        &stack,
        &bearer,
        "approval_pass_on",
        json!({"requestId": second}),
    )
    .await;
    let passing_row = age_retained_operation(&stack, &passing, retained_age()).await;
    let recovered = coordination(
        &stack,
        Some(&bearer),
        "approval_pass_on",
        json!({"requestId": second, "operationId": passing}),
    )
    .await;
    assert_eq!(recovered.returned()["kind"], "passedOn", "{recovered:?}");
    assert_eq!(retained_operation(&stack, &passing).await, passing_row);

    let deciding = decide_with_reply_held(&stack, &bearer, &mut holder, &second).await;
    age_retained_operation(&stack, &deciding, long_expired_age()).await;
    let fresh = coordination(
        &stack,
        Some(&bearer),
        "approval_decide",
        decide(second.as_str(), Some(&deciding)),
    )
    .await;
    assert_eq!(fresh.returned()["kind"], "alreadyDecided", "{fresh:?}");

    let secret = proof.secret.expose_secret().to_owned();
    assert_no_credentials(
        &[
            &bearerless,
            &spoofed,
            &hidden,
            &passed,
            &conflicting,
            &recovered,
            &fresh,
        ],
        &bearer,
        &secret,
    );
    drop(holder);
    stack.close().await;
}
