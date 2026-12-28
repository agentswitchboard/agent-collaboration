//! Store counterexamples for recovering a holder's owed endings (guard map G29).
//!
//! Recovery runs for one admitted holder and selects only its due Waiting and Owed rows.
//! Each test gives recovery a holder, a row or a population that one guard alone refuses.
use approval_request_protocol::{RaiseReply, RunRefusal, StopReply};
use central_storage::{CorruptReason, StoreFailure};
use fleet_approvals::{
    ApprovalApplyFailure, ApprovalEndingCursor, ApprovalHolderAdmission, ApprovalHolderScope,
};

use super::{
    approval_store_cases::{fixture_with_owner, raise_and_commit, snapshot},
    fixtures::{HOUR, enrollment, key, provider, provider_stop},
    native_approval_store::{NativeApprovalStoreFixture, ReadCellFault},
};

async fn recover(
    fixture: &NativeApprovalStoreFixture,
    holder: &ApprovalHolderScope,
) -> Result<Result<Option<ApprovalEndingCursor>, RunRefusal>, ApprovalApplyFailure> {
    let (reply, _) = fixture
        .apply(None, async |store| {
            store
                .recover_owed_approval_endings(
                    &ApprovalHolderAdmission::for_fixture_scope(holder),
                    None,
                )
                .await
        })
        .await;
    reply.map(|committed| committed.reply)
}

#[tokio::test]
async fn recovery_is_refused_for_a_holder_whose_enrollment_ended() {
    // Arrange
    let (fixture, holder, _) = fixture_with_owner().await;
    fixture.store_enrollment(&holder, "ended").await;

    // Act
    let reply = recover(&fixture, &holder).await;

    // Assert
    assert!(
        matches!(reply, Ok(Err(RunRefusal::EnrollmentEnded {}))),
        "recovery ran for a holder whose enrollment ended: {reply:?}"
    );
}

#[tokio::test]
async fn a_recovered_row_reporting_another_holder_is_corrupt() {
    // Arrange: one Waiting request past its deadline, read back under another enrollment.
    let (fixture, holder, requester) = fixture_with_owner().await;
    let request = provider(&key(&holder.run, 1), &requester, "Recovered scope");
    let (raised, _) = raise_and_commit(&fixture, &holder, &request).await;
    assert!(matches!(raised, RaiseReply::Receipt { .. }));
    fixture.clock.set_millis(HOUR);
    let before = snapshot(&fixture).await;
    let fault = ReadCellFault::text(
        include_str!("../../src/queries/read_recoverable_approval_rows.sql"),
        0,
        "enrollment_id",
        enrollment(0xa211, 0xa212).enrollment_id.as_str(),
    );

    // Act
    let (reply, _) = fixture
        .apply_with_read_fault(fault, async |store| {
            store
                .recover_owed_approval_endings(
                    &ApprovalHolderAdmission::for_fixture_scope(&holder),
                    None,
                )
                .await
        })
        .await;

    // Assert
    assert!(
        matches!(
            &reply,
            Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
                reason: CorruptReason::BadValue { column },
            })) if column == "approval_requests.recover_holder"
        ),
        "a recovered row from another holder was recovered: {reply:?}"
    );
    assert_eq!(snapshot(&fixture).await, before);
}

/// Copies the run's one settled ending 256 times: more settled endings than a run may
/// hold outstanding, which retention keeps for sixty days.
pub(super) const SETTLED_ENDINGS: &str = "
CREATE TEMP TABLE settled AS
WITH RECURSIVE copies(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM copies WHERE n < 256)
SELECT request.*, copies.n AS copy
FROM approval_lifecycle_requests AS request CROSS JOIN copies
WHERE request.record_state = 'ended';
UPDATE settled SET
    approval_row_id = printf('019b2000-0000-7000-8000-%012d', copy),
    request_id = printf('019d2000-0000-7000-8000-%012d', copy);
ALTER TABLE settled DROP COLUMN copy;
INSERT INTO approval_lifecycle_requests SELECT * FROM settled;
INSERT INTO approval_requests (approval_row_id,workspace_id,origin_kind,machine_id,created_at,updated_at)
SELECT settled.approval_row_id, holder.workspace_id, 'machine_session', settled.machine_id,
       settled.created_at, settled.updated_at
FROM settled JOIN actor_machine_sessions AS holder ON holder.central_session_id=settled.holder_session_id
    AND holder.current_machine_id=settled.machine_id AND holder.current_enrollment_id=settled.enrollment_id;
DROP TABLE settled;";

#[tokio::test]
async fn recovery_ignores_settled_endings_beyond_the_outstanding_bound() {
    // Arrange: 257 endings whose delivery is already settled.
    let (fixture, holder, requester) = fixture_with_owner().await;
    let request = provider(&key(&holder.run, 1), &requester, "Settled ending");
    let (raised, _) = raise_and_commit(&fixture, &holder, &request).await;
    assert!(matches!(raised, RaiseReply::Receipt { .. }));
    let (stopped, _) = fixture
        .apply(None, async |store| {
            store
                .stop_from_holder(
                    &ApprovalHolderAdmission::for_fixture_scope(&holder),
                    provider_stop(&request),
                )
                .await
        })
        .await;
    assert!(matches!(
        stopped.map(|committed| committed.reply),
        Ok(StopReply::Stands { .. })
    ));
    fixture.alter_fixture(SETTLED_ENDINGS).await;

    // Act
    let reply = recover(&fixture, &holder).await;

    // Assert
    assert!(
        matches!(reply, Ok(Ok(None))),
        "recovery selected settled endings: {reply:?}"
    );
}
