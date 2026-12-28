//! The deadline step applies only a current, undeferred due occurrence (guard map G52).
//!
//! The due runner lists an occurrence and then applies it in a later transaction; by then
//! the occurrence can have been replaced, or its attempt deferred. These tests call the step
//! directly with an occurrence the due table never recorded, and with one whose attempt
//! is deferred past the applying time.
use std::sync::Arc;

use central_engine_model::InstanceKey;
use fleet_approvals::ApprovalStoreTransaction;
use fleet_engine::{DueItemKey, DueKind, DueOwnerTiming, DueTableChange, plan_due_table_change};

use super::*;
use crate::composition_test_store::{CompositionStore, CountingIds, FixedClock, within_commit};

const HOUR: i64 = 3_600_000;
/// The approval request row the deadline names; no request is stored under it.
const ROW: &str = "019ac19f-aa00-7000-8000-00000000a1b0";

fn time(at: i64) -> EngineTime {
    EngineTime::from_timestamp_millis(at).unwrap()
}

fn deadline() -> ApprovalDeadline {
    ApprovalDeadline {
        subject: EngineSubject {
            kind: MachineKind("approval_request"),
            key: InstanceKey(ROW.to_owned()),
        },
        due_at: time(HOUR),
    }
}

#[tokio::test]
async fn a_deadline_the_due_table_does_not_hold_is_stale() {
    // Arrange
    let store = CompositionStore::open().await;
    let mut loan = store.loan().await;

    // Act
    let stale = within_commit(|scope| {
        Box::pin(async move {
            run_deadline(
                &mut loan,
                scope,
                deadline(),
                Arc::new(FixedClock(HOUR)),
                Arc::new(CountingIds::default()),
            )
            .await
            .map(|pending| matches!(pending, PendingDeadline::Stale))
        })
    })
    .await;

    // Assert
    assert!(
        matches!(stale, Ok(true)),
        "a deadline the due table does not hold was applied: {stale:?}"
    );
}

#[tokio::test]
async fn a_deadline_whose_attempt_is_corrupt_is_charged_and_not_applied() {
    // Arrange: the occurrence is due, and its stored attempt names a failure class no
    // reader knows.
    let store = CompositionStore::open().await;
    let mut loan = store.loan().await;
    let ids = CountingIds::default();
    let publish = plan_due_table_change(
        &DueTableChange::PublishItem(
            DueOwnerTiming::at(
                DueItemKey {
                    kind: DueKind::ApprovalRequestExpiry,
                    subject: InstanceKey(ROW.to_owned()),
                },
                time(HOUR),
            )
            .unwrap(),
        ),
        time(HOUR),
    )
    .unwrap();
    for write in publish.into_batch().statements {
        loan.execute_approval_statement(write.statement)
            .await
            .unwrap();
    }
    assert!(
        record_checked_attempt(
            &mut loan,
            &deadline().subject,
            None,
            ItemFailureClass::StatementRejected,
            time(HOUR),
            &ids,
        )
        .await
        .unwrap()
        .is_some()
    );
    loan.execute_approval_statement(central_storage::Statement {
        sql: "UPDATE engine_work_attempts SET last_failure = 'not_a_failure_class'",
        args: Vec::new(),
    })
    .await
    .unwrap();

    // Act
    let charged = within_commit(|scope| {
        Box::pin(async move {
            run_deadline(
                &mut loan,
                scope,
                deadline(),
                Arc::new(FixedClock(HOUR)),
                Arc::new(CountingIds::default()),
            )
            .await
            .map(|pending| matches!(pending, PendingDeadline::Failed(_)))
        })
    })
    .await;

    // Assert
    assert!(
        matches!(charged, Ok(true)),
        "a deadline whose attempt is corrupt was applied instead of charged: {charged:?}"
    );
}

#[tokio::test]
async fn a_deadline_whose_attempt_is_deferred_is_stale() {
    // Arrange: the occurrence is due, and its first failed attempt defers the next try.
    let store = CompositionStore::open().await;
    let mut loan = store.loan().await;
    let ids = CountingIds::default();
    let publish = plan_due_table_change(
        &DueTableChange::PublishItem(
            DueOwnerTiming::at(
                DueItemKey {
                    kind: DueKind::ApprovalRequestExpiry,
                    subject: InstanceKey(ROW.to_owned()),
                },
                time(HOUR),
            )
            .unwrap(),
        ),
        time(HOUR),
    )
    .unwrap();
    for write in publish.into_batch().statements {
        loan.execute_approval_statement(write.statement)
            .await
            .unwrap();
    }
    let failed = record_checked_attempt(
        &mut loan,
        &deadline().subject,
        None,
        ItemFailureClass::StatementRejected,
        time(HOUR),
        &ids,
    )
    .await
    .unwrap();
    assert!(failed.is_some());

    // Act
    let stale = within_commit(|scope| {
        Box::pin(async move {
            run_deadline(
                &mut loan,
                scope,
                deadline(),
                Arc::new(FixedClock(HOUR)),
                Arc::new(CountingIds::default()),
            )
            .await
            .map(|pending| matches!(pending, PendingDeadline::Stale))
        })
    })
    .await;

    // Assert
    assert!(
        matches!(stale, Ok(true)),
        "a deadline whose attempt is deferred was applied: {stale:?}"
    );
}
