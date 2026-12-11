//! `approvals/DEL-15` V13 (R48, R49) cases the matrix leaves to their own boundaries, through
//! the real path: Mac A's Hop 1 listener, `ApprovalOperations`, `ApprovalCoordinator`, the
//! session-proof owner over `credentials.sqlite`, the live link and real Tokio Central.
//!
//! An expired lost pass-on on a request that timed out while still the caller's: the omitted-id
//! write Central committed as `tooLate` is recovered from its receipt inside 24 hours and, once
//! the receipt expired, evaluated afresh as `tooLate` with a new receipt, which the same id then
//! replays; the same id with a different intent is an `operationConflict`. And the two proof
//! stages after the Hop 1 gate: a session with no local proof is refused before anything leaves
//! the Mac, and a proof Central does not accept is refused by Central, each distinctly.
#![expect(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::panic,
    reason = "Joined E2E cases fail at the unexpected boundary."
)]

use std::time::Duration;

use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use router_clock::RuntimeClock as _;
use serde_json::json;
use workspace_ids::CentralSessionId;

use super::fixture::TwoMacRemoteCreateStack;
use super::parent_approval_cases::{expired_age, retained_age, write_with_reply_held};
use super::parent_approval_deadline_case::live_until;
use super::parent_approval_probes::{CentralDispatchWatch, destinations};
use super::parent_approval_support::{
    ChildHolder, age_retained_operation, central_rows, coordination, parent_proof,
    request_log_size, request_state, retained_operation, text,
};

const FIRST_PARENT: &str = "019a0000-0000-7000-8000-00000000d1b1";
const SECOND_PARENT: &str = "019a0000-0000-7000-8000-00000000d1b2";
const MISSING_PROOF_OPERATION: &str = "019a0000-0000-7000-8000-00000000d1b3";
const REJECTED_PROOF_OPERATION: &str = "019a0000-0000-7000-8000-00000000d1b4";
/// Central's approval window (`approvals/R48`), the oracle's own literal.
const APPROVAL_WINDOW: Duration = Duration::from_secs(3_600);

#[tokio::test]
async fn an_expired_lost_pass_on_on_a_timed_out_request_is_too_late_afresh_with_a_new_receipt() {
    // Arrange: a live parent and two of its delegate's requests, raised now.
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (parent, parent_central, bearer) = stack
        .mac_a
        .start_operator_session(
            FIRST_PARENT,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let proof = parent_proof(&stack, &parent).await;
    let mut holder = ChildHolder::open(&stack).await;
    let child = holder.delegate_of(&stack, &proof.central_session_id).await;
    let raised_at = stack.clock.utc_now();
    let timed_out = holder.raise(&child, 1).await;
    tap.next().await.release().await;
    let other = holder.raise(&child, 2).await;
    tap.next().await.release().await;
    let routed = vec![vec![text("parent_session"), text(parent_central.as_str())]];
    // Both requests' hour runs out while the parent is still their destination, and Mac A
    // keeps its one live, renewed link throughout.
    let renewals = live_until(
        &stack,
        Some(&mut holder),
        raised_at + APPROVAL_WINDOW + Duration::from_secs(1),
    )
    .await;
    assert!(renewals >= 6, "an hour of 600-second bearers: {renewals}");
    assert!(
        stack
            .mac_a
            .mac
            .system
            .central_calls()
            .registered_link()
            .is_ok(),
        "Mac A's link lapsed during the drive"
    );
    assert_eq!(stack.mac_a.wire.log().connections(), 1);
    assert_eq!(
        request_state(&stack, &timed_out).await[0][0],
        text("waiting")
    );

    // Act: an omitted-id pass-on whose reply Central holds past the Mac's budget. Central
    // commits `tooLate` and ends the request as timed out.
    let lost = write_with_reply_held(
        &stack,
        &bearer,
        "approval_pass_on",
        json!({"requestId": timed_out}),
    )
    .await;
    assert_eq!(request_state(&stack, &timed_out).await[0][0], text("ended"));
    assert_eq!(destinations(&stack, &timed_out).await, routed);
    let pass_on = || json!({"requestId": timed_out, "operationId": lost});

    // Assert (R48): inside 24 hours the id recovers the first answer from its receipt.
    let first_receipt = age_retained_operation(&stack, &lost, retained_age()).await;
    let recovered = coordination(&stack, Some(&bearer), "approval_pass_on", pass_on()).await;
    assert_eq!(*recovered.returned(), json!({"kind": "tooLate"}));
    assert_eq!(retained_operation(&stack, &lost).await, first_receipt);

    // Act: written exactly 24 hours ago, the receipt no longer answers the id.
    let expired_receipt = age_retained_operation(&stack, &lost, expired_age()).await;
    let fresh = coordination(&stack, Some(&bearer), "approval_pass_on", pass_on()).await;

    // Assert: the request is still the caller's, timed out, so it is evaluated afresh as
    // `tooLate`, and Central retains a new receipt for the id.
    assert_eq!(*fresh.returned(), json!({"kind": "tooLate"}));
    let new_receipt = retained_operation(&stack, &lost).await;
    assert_eq!(new_receipt.len(), 1, "{new_receipt:?}");
    assert_ne!(new_receipt, expired_receipt, "no new receipt was retained");
    assert_eq!(destinations(&stack, &timed_out).await, routed);

    // Assert: the same id is answered from that new receipt.
    let replayed = coordination(&stack, Some(&bearer), "approval_pass_on", pass_on()).await;
    assert_eq!(*replayed.returned(), json!({"kind": "tooLate"}));
    assert_eq!(retained_operation(&stack, &lost).await, new_receipt);

    // Assert: the same id with another intent (pass on another request) conflicts, and the
    // receipt and the other request's routing stay as they were.
    let conflicting = coordination(
        &stack,
        Some(&bearer),
        "approval_pass_on",
        json!({"requestId": other, "operationId": lost}),
    )
    .await;
    assert_eq!(
        *conflicting.returned(),
        json!({"kind": "operationConflict"})
    );
    assert_eq!(retained_operation(&stack, &lost).await, new_receipt);
    assert_eq!(destinations(&stack, &other).await, routed);

    drop(holder);
    stack.close().await;
}

/// Replaces the session's stored secret hash with another of the same form, so the secret the
/// Mac presents no longer matches what Central holds.
async fn reject_session_secret(stack: &TwoMacRemoteCreateStack, session: &CentralSessionId) {
    let rows = central_rows(
        stack,
        "SELECT secret_hash FROM actor_machine_sessions WHERE central_session_id=?",
        &[session.as_str()],
    )
    .await;
    let [row] = rows.as_slice() else {
        panic!("expected one session row: {rows:?}");
    };
    let SqlValue::Text(stored) = &row[0] else {
        panic!("secret_hash is text: {row:?}");
    };
    let mut changed: Vec<char> = stored.chars().collect();
    changed[0] = if changed[0] == '0' { '1' } else { '0' };
    let changed: String = changed.into_iter().collect();
    let outcome = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap()
        .runtime()
        .statement_host()
        .run_batch(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: "UPDATE actor_machine_sessions SET secret_hash=? WHERE central_session_id=?",
                    args: vec![text(&changed), text(session.as_str())],
                },
                expect: RowExpectation::Exactly(1),
            }],
            alarm: AlarmUpdate::Unchanged,
        })
        .await
        .unwrap();
    assert!(
        matches!(outcome, BatchOutcome::Applied { .. }),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn a_missing_local_proof_and_a_proof_central_rejects_are_refused_distinctly() {
    // Arrange: two live parents, each with one waiting request of its own delegate.
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (_, first_central, first_bearer) = stack
        .mac_a
        .start_operator_session(
            FIRST_PARENT,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let (_, second_central, second_bearer) = stack
        .mac_a
        .start_operator_session(
            SECOND_PARENT,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let mut holder = ChildHolder::open(&stack).await;
    let first_child = holder.numbered_delegate_of(&stack, &first_central, 1).await;
    let second_child = holder
        .numbered_delegate_of(&stack, &second_central, 2)
        .await;
    let first_request = holder.raise(&first_child, 1).await;
    tap.next().await.release().await;
    let second_request = holder.raise(&second_child, 2).await;
    tap.next().await.release().await;
    let log_size = request_log_size(&stack).await;

    // Act (stage 2): the first parent's proof is gone from `credentials.sqlite`.
    assert!(
        stack
            .mac_a
            .credentials
            .lock()
            .await
            .delete_session_credential(&first_central)
            .await
            .unwrap()
    );
    let lookups = stack.mac_a.proof_lookups.lookups();
    let watch = CentralDispatchWatch::arm(&stack).await;
    let missing = watch
        .none_reach_central(coordination(
            &stack,
            Some(&first_bearer),
            "approval_pass_on",
            json!({"requestId": first_request, "operationId": MISSING_PROOF_OPERATION}),
        ))
        .await;

    // Assert: refused at the local proof, after looking it up, with nothing sent.
    assert_eq!(*missing.refused(), json!({"kind": "sessionNotAdmitted"}));
    assert_eq!(stack.mac_a.proof_lookups.lookups(), lookups + 1);
    assert_eq!(
        request_state(&stack, &first_request).await[0][0],
        text("waiting")
    );

    // Act (stage 3): Central no longer holds the secret the second parent presents.
    reject_session_secret(&stack, &second_central).await;
    let rejected = coordination(
        &stack,
        Some(&second_bearer),
        "approval_decide",
        json!({"requestId": second_request, "operationId": REJECTED_PROOF_OPERATION,
            "answer": {"kind": "approval", "optionId": 1}}),
    )
    .await;

    // Assert: refused by Central's proof check, distinctly, with nothing decided or retained.
    assert_eq!(
        *rejected.refused(),
        json!({"kind": "sessionProofNotAccepted"})
    );
    assert_eq!(
        request_state(&stack, &second_request).await[0][0],
        text("waiting")
    );
    assert_eq!(request_log_size(&stack).await, log_size);
    assert!(
        retained_operation(&stack, REJECTED_PROOF_OPERATION)
            .await
            .is_empty()
    );

    drop(holder);
    stack.close().await;
}
