//! Store counterexamples for erasing an ended request at its cutoff (guard map G65, G66).
//!
//! Erasure is due work: it reads the ended row by its indexed subject, checks the stored
//! cutoff against the ending, and writes a marker only while the run is active. Each test
//! changes one input of that work (the due occurrence, the clock, or one read cell) so only
//! the guard under test refuses or skips the erasure.
use central_storage::{CorruptReason, SafeInteger, SqlValue, StoreFailure};
use fleet_approvals::{ApprovalApplyFailure, ApprovalHolderAdmission};

use super::{
    approval_atomicity_erasure_cleanup::{due_work, stop_waiting},
    approval_atomicity_raise_stop::waiting_approval,
    fixtures::{HOUR, enrollment, time},
    guard_witness_compare_and_set::{apply_due_with_fault, ended_request_due, replacement_of},
    native_approval_store::{NativeApprovalStoreFixture, ReadCellFault},
};

const DUE_SUBJECT: &str = include_str!("../../src/queries/read_approval_due_subject.sql");
const RUN: &str = include_str!("../../src/queries/read_approval_run.sql");

fn corrupt_column<T>(result: &Result<T, ApprovalApplyFailure>, column: &str) -> bool {
    matches!(
        result,
        Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
            reason: CorruptReason::BadValue { column: found },
        })) if found == column
    )
}

async fn apply_due_at(
    fixture: &NativeApprovalStoreFixture,
    due: &central_engine_model::DueRow,
    occurrence: i64,
) -> Result<(), ApprovalApplyFailure> {
    let (applied, _) = fixture
        .apply(None, async |store| {
            store
                .apply_approval_due_work(&due.key, time(occurrence))
                .await
        })
        .await;
    applied.map(|committed| committed.reply)
}

async fn requests_left(fixture: &NativeApprovalStoreFixture) -> Vec<String> {
    fixture
        .inspect_rows("SELECT request_id FROM approval_lifecycle_requests")
        .await
}

#[tokio::test]
async fn erasure_due_at_another_occurrence_than_the_cutoff_erases_nothing() {
    // Arrange: the clock has passed the cutoff, but the work names the millisecond before it.
    let (fixture, due) = ended_request_due().await;

    // Act
    let erased = apply_due_at(&fixture, &due, due.occurrence_ms - 1).await;

    // Assert
    assert!(erased.is_ok(), "{erased:?}");
    assert_eq!(
        requests_left(&fixture).await.len(),
        1,
        "a request was erased at another occurrence than its cutoff"
    );
}

#[tokio::test]
async fn erasure_due_before_the_cutoff_erases_nothing() {
    // Arrange: the work names the cutoff, but the clock is a millisecond before it.
    let (fixture, due) = ended_request_due().await;
    fixture.clock.set_millis(due.occurrence_ms - 1);

    // Act
    let erased = apply_due_at(&fixture, &due, due.occurrence_ms).await;

    // Assert
    assert!(erased.is_ok(), "{erased:?}");
    assert_eq!(
        requests_left(&fixture).await.len(),
        1,
        "a request was erased before its cutoff"
    );
}

#[tokio::test]
async fn an_indexed_cutoff_that_disagrees_with_the_ending_is_corrupt() {
    // Arrange: the indexed cutoff reads a millisecond after the one the ending gives.
    let (fixture, due) = ended_request_due().await;
    let fault = ReadCellFault {
        statement: DUE_SUBJECT,
        skip: 0,
        column: "erase_after_ms",
        replacement: SqlValue::Integer(SafeInteger::new(due.occurrence_ms + 1).unwrap()),
    };

    // Act
    let erased = apply_due_with_fault(&fixture, &due, fault).await;

    // Assert
    assert!(
        corrupt_column(&erased, "approval_requests.erase_after_ms"),
        "a request whose indexed cutoff disagrees with its ending was erased: {erased:?}"
    );
}

#[tokio::test]
async fn a_waiting_request_with_an_indexed_cutoff_is_corrupt() {
    // Arrange: the waiting request's deadline is due; its read reports a cutoff.
    let (fixture, _, _, _, _) = waiting_approval("Waiting with a cutoff").await;
    let due = due_work(&fixture, "").await;
    fixture.clock.set_millis(HOUR);
    let fault = ReadCellFault {
        statement: DUE_SUBJECT,
        skip: 0,
        column: "erase_after_ms",
        replacement: SqlValue::Integer(SafeInteger::new(HOUR).unwrap()),
    };

    // Act
    let applied = apply_due_with_fault(&fixture, &due, fault).await;

    // Assert
    assert!(
        corrupt_column(&applied, "approval_requests.erase_after_ms"),
        "a waiting request with an indexed cutoff was applied: {applied:?}"
    );
}

#[tokio::test]
async fn an_ending_whose_cutoff_is_outside_supported_time_is_corrupt() {
    // Arrange: the stored ending and its indexed cutoff both lie before supported time.
    let (fixture, due) = ended_request_due().await;
    fixture
        .alter_fixture(
            "UPDATE approval_lifecycle_requests
             SET ended_at = '0001-01-01T00:00:00.000Z', erase_after_ms = -62130412800000",
        )
        .await;

    // Act
    let erased = apply_due_at(&fixture, &due, due.occurrence_ms).await;

    // Assert
    assert!(
        corrupt_column(&erased, "approval_requests.erase_after_ms"),
        "an ending whose cutoff lies outside supported time was read: {erased:?}"
    );
}

#[tokio::test]
async fn erasing_a_request_whose_run_reads_another_enrollment_is_corrupt() {
    // Arrange: the request's run reads back under another enrollment.
    let (fixture, due) = ended_request_due().await;
    let fault = ReadCellFault::text(
        RUN,
        0,
        "enrollment_id",
        enrollment(0xa281, 0xa282).enrollment_id.as_str(),
    );

    // Act
    let erased = apply_due_with_fault(&fixture, &due, fault).await;

    // Assert
    assert!(
        corrupt_column(&erased, "approval_requests.router_run_id"),
        "a request was erased under a run of another enrollment: {erased:?}"
    );
}

#[tokio::test]
async fn erasing_a_request_of_a_retired_run_leaves_no_marker() {
    // Arrange: the request's run is replaced before its erasure falls due.
    let (fixture, holder, _, raise, _) = waiting_approval("Retired before erasure").await;
    stop_waiting(&fixture, &holder, &raise).await;
    let (registered, _) = fixture
        .apply(None, async |store| {
            store
                .register_approval_run(&ApprovalHolderAdmission::for_fixture_scope(
                    &replacement_of(&holder, 0xa283),
                ))
                .await
        })
        .await;
    assert!(registered.is_ok());
    let due = due_work(&fixture, "").await;
    fixture.clock.set_millis(due.effective_due_ms);

    // Act
    let erased = apply_due_at(&fixture, &due, due.occurrence_ms).await;

    // Assert
    assert!(
        erased.is_ok(),
        "erasing a request of a retired run tried to leave a marker: {erased:?}"
    );
    assert!(requests_left(&fixture).await.is_empty());
    assert!(
        fixture
            .inspect_rows("SELECT request_id FROM approval_erased_requests")
            .await
            .is_empty()
    );
}
