//! Store counterexamples for read-side guards (guard map G09, G15).
//!
//! Each test drives a public store command on real SQLite and changes one cell of one read,
//! so a projection disagrees with the row it names. Only the targeted guard refuses it.
use approval_request_protocol::RaiseReply;
use central_storage::{CorruptReason, StoreFailure};
use fleet_approvals::{ApprovalApplyFailure, ApprovalHolderAdmission, ApprovalHolderCommand};

use super::{
    approval_store_cases::{decide_input, fixture_with_owner, raise_and_commit, snapshot},
    fixtures::{enrollment, key, person, provider, request_id},
    native_approval_store::ReadCellFault,
};

/// The failure is corruption of exactly `column`.
fn corrupt_column<T: std::fmt::Debug>(
    result: &Result<T, ApprovalApplyFailure>,
    column: &str,
) -> bool {
    matches!(
        result,
        Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
            reason: CorruptReason::BadValue { column: found },
        })) if found == column
    )
}

#[tokio::test]
async fn a_lookup_naming_another_request_than_its_row_is_corrupt() {
    // Arrange: a retained request, then a replay whose lookup reports another request id.
    let (fixture, holder, requester) = fixture_with_owner().await;
    let request = provider(&key(&holder.run, 1), &requester, "Admitted row identity");
    let (raised, _) = raise_and_commit(&fixture, &holder, &request).await;
    assert!(matches!(raised, RaiseReply::Receipt { .. }));
    let before = snapshot(&fixture).await;
    let fault = ReadCellFault::text(
        include_str!("../../src/queries/read_approval_request.sql"),
        0,
        "request_id",
        request_id(2).to_string(),
    );

    // Act
    let (reply, evidence) = fixture
        .apply_with_read_fault(fault, async |store| {
            store
                .apply_holder_command(
                    &ApprovalHolderAdmission::for_fixture_scope(&holder),
                    ApprovalHolderCommand::Raise(Box::new(request.clone())),
                )
                .await
        })
        .await;

    // Assert
    assert!(
        corrupt_column(&reply, "approval_requests.admitted_row"),
        "a lookup naming another request than its row was admitted: {reply:?}"
    );
    assert!(evidence.sql_writes.is_empty());
    assert_eq!(snapshot(&fixture).await, before);
}

#[tokio::test]
async fn a_lookup_whose_row_reports_another_scope_is_corrupt() {
    // Arrange: a waiting request, then a person's decision whose People lookup reports the
    // request on another machine. Only the holder path hides another scope before this check.
    let (fixture, holder, requester) = fixture_with_owner().await;
    let request = provider(&key(&holder.run, 1), &requester, "Admitted row scope");
    let (raised, _) = raise_and_commit(&fixture, &holder, &request).await;
    assert!(matches!(raised, RaiseReply::Receipt { .. }));
    let before = snapshot(&fixture).await;
    let fault = ReadCellFault::text(
        include_str!("../../src/queries/read_people_approval_request.sql"),
        0,
        "machine_id",
        enrollment(0xb091, 0xb092).machine_id.to_string(),
    );

    // Act
    let (reply, evidence) = fixture
        .apply_with_read_fault(fault, async |store| {
            store
                .fixture_decide_approval(
                    &holder.organization_id,
                    person(11),
                    decide_input(request.request_id(), 101, 1),
                )
                .await
        })
        .await;

    // Assert
    assert!(
        corrupt_column(&reply, "approval_requests.admitted_row"),
        "a lookup whose row reports another scope was admitted: {reply:?}"
    );
    assert!(evidence.sql_writes.is_empty());
    assert_eq!(snapshot(&fixture).await, before);
}

/// Copies the run's one waiting request 256 times, leaving 257 outstanding: one more
/// than any run can reach through the store.
const OVERFULL_RUN: &str = "
WITH RECURSIVE copies(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM copies WHERE n < 256)
INSERT INTO approval_lifecycle_requests (
    approval_row_id, organization_id, machine_id, enrollment_id, router_run_id,
    request_id, contents_digest, record_state, request_kind, holder_session_id,
    offer_json, waiting_status, first_saved_at, deadline_ms, created_at, updated_at
)
SELECT
    printf('019b1000-0000-7000-8000-%012d', n), organization_id, machine_id, enrollment_id,
    router_run_id, printf('019d1000-0000-7000-8000-%012d', n), contents_digest, record_state,
    request_kind, holder_session_id, offer_json, waiting_status, first_saved_at, deadline_ms,
    created_at, updated_at
FROM copies CROSS JOIN (SELECT * FROM approval_lifecycle_requests WHERE record_state = 'waiting') AS source;
INSERT INTO approval_requests (approval_row_id,workspace_id,origin_kind,machine_id,created_at,updated_at)
SELECT request.approval_row_id, holder.workspace_id, 'machine_session', request.machine_id,
       request.created_at, request.updated_at
FROM approval_lifecycle_requests AS request
JOIN actor_machine_sessions AS holder ON holder.central_session_id=request.holder_session_id
    AND holder.current_machine_id=request.machine_id AND holder.current_enrollment_id=request.enrollment_id
WHERE request.approval_row_id LIKE '019b1000-0000-7000-8000-%'";

#[tokio::test]
async fn more_outstanding_requests_than_a_run_can_hold_are_corrupt() {
    // Arrange
    let (fixture, holder, requester) = fixture_with_owner().await;
    let first = provider(&key(&holder.run, 1), &requester, "First outstanding");
    let (raised, _) = raise_and_commit(&fixture, &holder, &first).await;
    assert!(matches!(raised, RaiseReply::Receipt { .. }));
    fixture.alter_fixture(OVERFULL_RUN).await;
    let next = provider(&key(&holder.run, 2), &requester, "Over capacity");
    let before = snapshot(&fixture).await;

    // Act
    let (reply, evidence) = fixture
        .apply(None, async |store| {
            store
                .apply_holder_command(
                    &ApprovalHolderAdmission::for_fixture_scope(&holder),
                    ApprovalHolderCommand::Raise(Box::new(next.clone())),
                )
                .await
        })
        .await;

    // Assert
    assert!(
        corrupt_column(&reply, "approval_requests.outstanding"),
        "a run holding more outstanding requests than its bound was counted: {reply:?}"
    );
    assert!(evidence.sql_writes.is_empty());
    assert_eq!(snapshot(&fixture).await, before);
}
