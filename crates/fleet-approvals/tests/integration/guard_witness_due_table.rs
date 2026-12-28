//! Counterexamples for the Engine due-table planner the approval store writes through
//! (guard map G90).
//!
//! The planner accepts only on-grid items that name a subject, and an item published as
//! the follow-up to its owner's insert appears only when that insert changed a row. These
//! tests plan through the public planner and apply its statements on the fixture's real
//! central schema.
use central_engine_model::InstanceKey;
use central_storage::{CorruptReason, Statement, StoreFailure};
use fleet_approvals::ApprovalStoreTransaction;
use fleet_engine::{DueItemKey, DueKind, DueOwnerTiming, DueTableChange, plan_due_table_change};

use super::{
    fixtures::{HOUR, time},
    native_approval_store::NativeApprovalStoreFixture,
};

/// An owner insert that changes no row, leaving `changes()` at zero for the publication.
const INSERT_THAT_CHANGED_NOTHING: Statement = Statement {
    sql: "UPDATE approval_lifecycle_requests SET updated_at = updated_at WHERE 0",
    args: Vec::new(),
};

#[test]
fn a_due_item_without_a_subject_is_corrupt() {
    // Arrange
    let key = DueItemKey {
        kind: DueKind::ApprovalRequestExpiry,
        subject: InstanceKey(String::new()),
    };

    // Act
    let planned = plan_due_table_change(&DueTableChange::RemoveItem(key), time(0))
        .map(|writes| writes.into_batch().statements.len());

    // Assert
    assert!(
        matches!(
            &planned,
            Err(StoreFailure::Corrupt {
                reason: CorruptReason::BadValue { column },
            }) if column == "engine_due_entries.subject_key"
        ),
        "a due item without a subject was planned: {planned:?}"
    );
}

#[test]
fn workspace_drains_require_a_subject_and_use_the_grid() {
    let mut key = DueItemKey {
        kind: DueKind::WorkspaceDrain,
        subject: InstanceKey(String::new()),
    };
    assert!(
        matches!(plan_due_table_change(&DueTableChange::RemoveItem(key.clone()), time(0)),
        Err(StoreFailure::Corrupt {reason: CorruptReason::BadValue {column}}) if column == "engine_due_entries.subject_key")
    );
    key.subject = InstanceKey("019f0000-0000-7000-8000-000000000006".to_owned());
    assert!(
        DueKind::GRID.contains(&key.kind),
        "workspace drain is missing from the engine grid"
    );
    assert_eq!(
        plan_due_table_change(&DueTableChange::RemoveItem(key), time(0))
            .unwrap()
            .into_batch()
            .statements
            .len(),
        1
    );
}

#[test]
fn publishing_a_due_item_must_change_exactly_one_row() {
    // Arrange
    let key = DueItemKey {
        kind: DueKind::ApprovalRequestExpiry,
        subject: InstanceKey("guard-witness-item".to_owned()),
    };

    // Act
    let writes = plan_due_table_change(
        &DueTableChange::PublishItem(DueOwnerTiming::at(key, time(HOUR)).unwrap()),
        time(0),
    )
    .unwrap();

    // Assert
    let batch = writes.into_batch();
    let [publish] = batch.statements.as_slice() else {
        panic!("a due item is published with one write");
    };
    assert!(
        publish.expect.admits(1) && !publish.expect.admits(0) && !publish.expect.admits(2),
        "a due item publication accepts a write that changed no row or several"
    );
}

#[tokio::test]
async fn an_inserted_item_is_not_published_after_an_insert_that_changed_nothing() {
    // Arrange
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    let key = DueItemKey {
        kind: DueKind::ApprovalRequestExpiry,
        subject: InstanceKey("guard-witness-item".to_owned()),
    };
    let publish = plan_due_table_change(
        &DueTableChange::PublishInsertedItem(DueOwnerTiming::at(key, time(HOUR)).unwrap()),
        time(0),
    )
    .unwrap();

    // Act
    let (applied, _) = fixture
        .apply_on_loan(None, async |loan, _, _| {
            loan.execute_approval_statement(INSERT_THAT_CHANGED_NOTHING)
                .await?;
            for write in publish.into_batch().statements {
                loan.execute_approval_statement(write.statement).await?;
            }
            Ok(())
        })
        .await;

    // Assert
    let applied = applied.map(|_| ());
    assert!(applied.is_ok(), "{applied:?}");
    assert!(
        fixture
            .inspect_rows("SELECT subject_key FROM engine_due_entries")
            .await
            .is_empty(),
        "an item was published after an insert that changed nothing"
    );
}
