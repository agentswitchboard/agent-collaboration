//! Store counterexamples for retired-marker and ended-enrollment cleanup
//! (guard map G68, G69, G71, G85, G86).
//!
//! Cleanup is due work anchored on one run row. Each test either names the wrong occurrence,
//! has the anchor read report one cell the stored row does not hold, or stores a run state
//! the cleanup must leave alone, so only the guard under test refuses or skips the change.
use central_engine_model::{DueRow, LAST_ALARM_GRID_UNIX_MILLIS};
use central_storage::{CorruptReason, SafeInteger, SqlValue, StoreFailure};
use fleet_approvals::{
    ApprovalApplyFailure, ApprovalEnrollmentScope, ApprovalHolderAdmission, ApprovalHolderScope,
};

use super::{
    approval_atomicity_erasure_cleanup::{due_work, end_enrollment},
    approval_retention_boundary::fixture_with_erased_marker,
    approval_store_cases::{fixture_with_owner, raise_and_commit},
    fixtures::{key, provider, provider_stop, time},
    foreign_organization::other_organization,
    guard_witness_compare_and_set::{apply_due_with_fault, replacement_of},
    native_approval_store::{NativeApprovalStoreFixture, ReadCellFault},
};

const LAST_RUN: &str = include_str!("../../src/queries/read_last_approval_run.sql");
const RUN: &str = include_str!("../../src/queries/read_approval_run.sql");
const FIRST_RUN: &str = "019ac19f-aa00-7000-8000-00000000a103";

fn corrupt_column<T>(result: &Result<T, ApprovalApplyFailure>, column: &str) -> bool {
    matches!(
        result,
        Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
            reason: CorruptReason::BadValue { column: found },
        })) if found == column
    )
}

fn guard_changed<T>(result: &Result<T, ApprovalApplyFailure>) -> bool {
    matches!(result, Err(ApprovalApplyFailure::GuardChanged))
}

fn cleanup_fault(column: &'static str, occurrence: i64) -> ReadCellFault {
    ReadCellFault {
        statement: RUN,
        skip: 0,
        column,
        replacement: SqlValue::Integer(SafeInteger::new(occurrence).unwrap()),
    }
}

async fn register_replacement(
    fixture: &NativeApprovalStoreFixture,
    holder: &ApprovalHolderScope,
    run: u16,
) -> ApprovalHolderScope {
    let replacement = replacement_of(holder, run);
    let (registered, _) = fixture
        .apply(None, async |store| {
            store
                .register_approval_run(&ApprovalHolderAdmission::for_fixture_scope(&replacement))
                .await
        })
        .await;
    assert!(registered.is_ok(), "{:?}", registered.map(|c| c.reply));
    replacement
}

async fn apply_at(
    fixture: &NativeApprovalStoreFixture,
    due: &DueRow,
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

async fn runs(fixture: &NativeApprovalStoreFixture) -> Vec<String> {
    fixture
        .inspect_rows("SELECT router_run_id FROM approval_router_runs ORDER BY registration_order")
        .await
}

async fn has_due(fixture: &NativeApprovalStoreFixture, prefix: &str) -> bool {
    fixture
        .due_rows(time(LAST_ALARM_GRID_UNIX_MILLIS), 300)
        .await
        .iter()
        .any(|due| due.key.0.starts_with(prefix))
}

/// The first run holds an erased marker and has been replaced, so its marker cleanup is due.
async fn retired_marker_due() -> (NativeApprovalStoreFixture, ApprovalHolderScope, DueRow) {
    let (fixture, holder, _) = fixture_with_erased_marker().await;
    let replacement = register_replacement(&fixture, &holder, 0xa291).await;
    let due = due_work(&fixture, "retired-run:").await;
    fixture.clock.set_millis(due.effective_due_ms);
    (fixture, replacement, due)
}

/// The enrollment has ended under its only run, so its cleanup is due.
async fn ended_enrollment_due() -> (NativeApprovalStoreFixture, ApprovalHolderScope, DueRow) {
    let (fixture, holder, _) = fixture_with_owner().await;
    end_enrollment(&fixture, &holder).await;
    let due = due_work(&fixture, "ended-enrollment:").await;
    fixture.clock.set_millis(due.effective_due_ms);
    (fixture, holder, due)
}

#[tokio::test]
async fn retired_marker_cleanup_for_another_organizations_run_is_corrupt() {
    // Arrange
    let (fixture, _, due) = retired_marker_due().await;
    let fault = ReadCellFault::text(RUN, 0, "organization_id", other_organization().as_str());

    // Act
    let cleaned = apply_due_with_fault(&fixture, &due, fault).await;

    // Assert
    assert!(
        corrupt_column(&cleaned, "approval_router_runs.retired_at"),
        "markers of another organization's run were cleaned: {cleaned:?}"
    );
}

#[tokio::test]
async fn retired_marker_cleanup_at_another_occurrence_is_corrupt() {
    // Arrange
    let (fixture, _, due) = retired_marker_due().await;

    // Act
    let cleaned = apply_at(&fixture, &due, due.occurrence_ms + 1).await;

    // Assert
    assert!(
        corrupt_column(&cleaned, "approval_router_runs.retired_at"),
        "markers were cleaned at another occurrence than the retirement: {cleaned:?}"
    );
}

#[tokio::test]
async fn the_last_marker_page_without_a_parked_enrollment_wakes_nothing() {
    // Arrange: the enrollment is still live, so no enrollment cleanup is parked.
    let (fixture, _, due) = retired_marker_due().await;

    // Act
    let cleaned = apply_at(&fixture, &due, due.occurrence_ms).await;

    // Assert
    assert!(cleaned.is_ok(), "{cleaned:?}");
    assert!(!has_due(&fixture, "ended-enrollment:").await);
}

#[tokio::test]
async fn a_parked_enrollment_stays_parked_while_another_run_holds_markers() {
    // Arrange: both runs hold an erased marker; the enrollment ends and its cleanup parks.
    let (fixture, holder, requester) = fixture_with_owner().await;
    let first = provider(&key(&holder.run, 1), &requester, "First run ending");
    let second_run = replacement_of(&holder, 0xa292);
    erase_one(&fixture, &holder, &first).await;
    register_replacement(&fixture, &holder, 0xa292).await;
    let second = provider(&key(&second_run.run, 2), &requester, "Second run ending");
    erase_one(&fixture, &second_run, &second).await;
    end_enrollment(&fixture, &second_run).await;
    let parked = due_work(&fixture, "ended-enrollment:").await;
    fixture.clock.set_millis(parked.effective_due_ms);
    assert!(
        apply_at(&fixture, &parked, parked.occurrence_ms)
            .await
            .is_ok()
    );
    assert!(!has_due(&fixture, "ended-enrollment:").await);
    let first_markers = fixture
        .due_rows(time(LAST_ALARM_GRID_UNIX_MILLIS), 300)
        .await
        .into_iter()
        .find(|due| due.key.0 == format!("retired-run:{FIRST_RUN}"))
        .expect("the first run's marker cleanup must be due");

    // Act
    let cleaned = apply_at(&fixture, &first_markers, first_markers.occurrence_ms).await;

    // Assert
    assert!(cleaned.is_ok(), "{cleaned:?}");
    assert!(
        !has_due(&fixture, "ended-enrollment:").await,
        "a parked enrollment woke while another run still holds markers"
    );
}

/// Raises, stops and erases one request on `holder`, leaving its erased marker.
async fn erase_one(
    fixture: &NativeApprovalStoreFixture,
    holder: &ApprovalHolderScope,
    raise: &approval_request_protocol::Raise,
) {
    assert!(matches!(
        raise_and_commit(fixture, holder, raise).await.0,
        approval_request_protocol::RaiseReply::Receipt { .. }
    ));
    let (stopped, _) = fixture
        .apply(None, async |store| {
            store
                .stop_from_holder(
                    &ApprovalHolderAdmission::for_fixture_scope(holder),
                    provider_stop(raise),
                )
                .await
        })
        .await;
    assert!(stopped.is_ok());
    let row = fixture
        .due_rows(time(LAST_ALARM_GRID_UNIX_MILLIS), 300)
        .await
        .into_iter()
        .find(|due| !due.key.0.contains(':'))
        .expect("the ending's erasure must be due");
    fixture.clock.set_millis(row.effective_due_ms);
    assert!(apply_at(fixture, &row, row.occurrence_ms).await.is_ok());
}

#[tokio::test]
async fn enrollment_cleanup_for_another_organizations_run_is_corrupt() {
    // Arrange
    let (fixture, _, due) = ended_enrollment_due().await;
    let fault = ReadCellFault::text(RUN, 0, "organization_id", other_organization().as_str());

    // Act
    let cleaned = apply_due_with_fault(&fixture, &due, fault).await;

    // Assert
    assert!(
        corrupt_column(&cleaned, "approval_router_runs.enrollment_cleanup_ms"),
        "another organization's enrollment was cleaned: {cleaned:?}"
    );
}

#[tokio::test]
async fn enrollment_cleanup_at_another_occurrence_is_corrupt() {
    // Arrange
    let (fixture, _, due) = ended_enrollment_due().await;

    // Act
    let cleaned = apply_at(&fixture, &due, due.occurrence_ms + 1).await;

    // Assert
    assert!(
        corrupt_column(&cleaned, "approval_router_runs.enrollment_cleanup_ms"),
        "an enrollment was cleaned at another occurrence than its end: {cleaned:?}"
    );
}

#[tokio::test]
async fn a_reenrolled_enrollment_keeps_its_runs() {
    // Arrange: the enrollment is live again before its cleanup runs.
    let (fixture, holder, due) = ended_enrollment_due().await;
    fixture.store_enrollment(&holder, "live").await;

    // Act
    let cleaned = apply_at(&fixture, &due, due.occurrence_ms).await;

    // Assert
    assert!(cleaned.is_ok(), "{cleaned:?}");
    assert_eq!(
        runs(&fixture).await,
        [FIRST_RUN],
        "a live enrollment's runs were cleaned"
    );
}

#[tokio::test]
async fn ending_an_enrollment_stamps_its_cleanup_once() {
    // Arrange: the cleanup is stamped and parked; the next end reads it unstamped.
    let (fixture, holder, _) = fixture_with_owner().await;
    end_enrollment(&fixture, &holder).await;
    fixture
        .alter_fixture("UPDATE approval_router_runs SET enrollment_cleanup_due_ms = NULL")
        .await;
    let fault = ReadCellFault {
        statement: LAST_RUN,
        skip: 0,
        column: "enrollment_cleanup_ms",
        replacement: SqlValue::Null,
    };
    let scope = ApprovalEnrollmentScope {
        organization_id: holder.organization_id.clone(),
        enrollment: holder.run.enrollment.clone(),
    };

    // Act
    let (ended, _) = fixture
        .apply_with_read_fault(fault, async |store| {
            store.end_approval_enrollment(&scope).await
        })
        .await;

    // Assert
    let ended = ended.map(|committed| committed.reply);
    assert!(
        guard_changed(&ended),
        "an enrollment cleanup was stamped twice: {ended:?}"
    );
}

#[tokio::test]
async fn parking_enrollment_cleanup_needs_its_stored_occurrence() {
    // Arrange: markers remain, so the cleanup parks; the stored occurrence is a
    // millisecond later than the one its read reports.
    let (fixture, holder, _) = fixture_with_erased_marker().await;
    end_enrollment(&fixture, &holder).await;
    let due = due_work(&fixture, "ended-enrollment:").await;
    fixture.clock.set_millis(due.effective_due_ms);
    fixture
        .alter_fixture(
            "UPDATE approval_router_runs SET enrollment_cleanup_ms = enrollment_cleanup_ms + 1",
        )
        .await;

    // Act
    let parked = apply_due_with_fault(
        &fixture,
        &due,
        cleanup_fault("enrollment_cleanup_ms", due.occurrence_ms),
    )
    .await;

    // Assert
    assert!(
        guard_changed(&parked),
        "an enrollment cleanup parked at an occurrence it does not store: {parked:?}"
    );
}

#[tokio::test]
async fn deleting_the_last_run_needs_its_stored_occurrence() {
    // Arrange: the stored occurrence is a millisecond later than the one its read reports.
    let (fixture, _, due) = ended_enrollment_due().await;
    fixture
        .alter_fixture(
            "UPDATE approval_router_runs SET enrollment_cleanup_ms = enrollment_cleanup_ms + 1",
        )
        .await;

    // Act
    let cleaned = apply_due_with_fault(
        &fixture,
        &due,
        cleanup_fault("enrollment_cleanup_ms", due.occurrence_ms),
    )
    .await;

    // Assert
    assert!(
        guard_changed(&cleaned),
        "the last run was deleted at an occurrence it does not store: {cleaned:?}"
    );
}

#[tokio::test]
async fn enrollment_cleanup_keeps_an_earlier_run_that_is_not_retired() {
    // Arrange: the enrollment ended under its second run; the first is stored active.
    let (fixture, holder, _) = fixture_with_owner().await;
    let second = register_replacement(&fixture, &holder, 0xa293).await;
    end_enrollment(&fixture, &second).await;
    fixture
        .alter_fixture(
            "UPDATE approval_router_runs
             SET retired_at = NULL, updated_at = registered_at, marker_cleanup_due_ms = NULL
             WHERE router_run_id = '019ac19f-aa00-7000-8000-00000000a103'",
        )
        .await;
    let due = due_work(&fixture, "ended-enrollment:").await;
    fixture.clock.set_millis(due.effective_due_ms);

    // Act
    let cleaned = apply_at(&fixture, &due, due.occurrence_ms).await;

    // Assert
    assert!(cleaned.is_ok(), "{cleaned:?}");
    assert!(
        runs(&fixture).await.iter().any(|run| run == FIRST_RUN),
        "an unretired run was deleted with its ended enrollment"
    );
}

#[tokio::test]
async fn marker_cleanup_is_not_scheduled_on_a_run_stored_active() {
    // Arrange: the first run's markers are due; it is stored active again, and its read
    // still reports the retirement.
    let (fixture, replacement, due) = retired_marker_due().await;
    let (retired, _) = fixture
        .apply(None, async |store| {
            store
                .retire_approval_run(&ApprovalHolderAdmission::for_fixture_scope(&replacement))
                .await
        })
        .await;
    assert!(matches!(retired.map(|c| c.reply), Ok(Ok(()))));
    let [retired_at] = fixture
        .inspect_rows(
            "SELECT retired_at FROM approval_router_runs
             WHERE router_run_id = '019ac19f-aa00-7000-8000-00000000a103'",
        )
        .await
        .try_into()
        .unwrap();
    fixture
        .alter_fixture(
            "UPDATE approval_router_runs SET retired_at = NULL
             WHERE router_run_id = '019ac19f-aa00-7000-8000-00000000a103'",
        )
        .await;
    let fault = ReadCellFault::text(RUN, 0, "retired_at", retired_at);

    // Act
    let cleaned = apply_due_with_fault(&fixture, &due, fault).await;

    // Assert
    assert!(
        guard_changed(&cleaned),
        "a marker cleanup was scheduled on a run that is not retired: {cleaned:?}"
    );
}
