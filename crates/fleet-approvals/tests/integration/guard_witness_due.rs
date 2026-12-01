//! Store counterexamples for matching an indexed due occurrence (guard map G52).
//!
//! The deadline lane asks the store whether an occurrence is still the request's current
//! due item before it reads the row. These tests ask about an occurrence that is not yet
//! due, and about one the due table never recorded.
use approval_request_protocol::RaiseReply;
use central_engine_model::DueRow;
use fleet_approvals::ApprovalApplyingStore;

use super::{
    approval_store_cases::{fixture_with_owner, raise_and_commit},
    fixtures::{HOUR, key, provider, time},
    native_approval_store::{
        NativeApprovalStoreFixture, NativeApprovalTransaction, StoredSessionFacts,
    },
};

type FixtureStore<'loan> =
    ApprovalApplyingStore<'loan, NativeApprovalTransaction, StoredSessionFacts>;

/// A waiting request and its one deadline due item.
async fn waiting_deadline() -> (NativeApprovalStoreFixture, DueRow) {
    let (fixture, holder, requester) = fixture_with_owner().await;
    let request = provider(&key(&holder.run, 1), &requester, "Due occurrence");
    assert!(matches!(
        raise_and_commit(&fixture, &holder, &request).await.0,
        RaiseReply::Receipt { .. }
    ));
    let due = fixture.due_rows(time(10 * HOUR), 10).await;
    let [deadline] = due.as_slice() else {
        panic!("a waiting request has one due item, got {due:?}");
    };
    (fixture, deadline.clone())
}

async fn is_current(
    fixture: &NativeApprovalStoreFixture,
    due: &DueRow,
    occurrence_ms: i64,
    now_ms: i64,
) -> bool {
    let (outcome, _) = fixture
        .apply_on_loan(None, async |loan, _, _| {
            Ok(FixtureStore::approval_due_is_current(
                loan,
                &due.key,
                time(occurrence_ms),
                time(now_ms),
            )
            .await?)
        })
        .await;
    outcome.unwrap().1
}

#[tokio::test]
async fn a_recorded_occurrence_is_not_current_before_it_is_due() {
    // Arrange
    let (fixture, deadline) = waiting_deadline().await;

    // Act
    let current = is_current(
        &fixture,
        &deadline,
        deadline.occurrence_ms,
        deadline.occurrence_ms - 1,
    )
    .await;

    // Assert
    assert!(
        !current,
        "an occurrence was current a millisecond before it was due"
    );
}

#[tokio::test]
async fn an_occurrence_the_due_table_never_recorded_is_not_current() {
    // Arrange: the next five-minute mark after the recorded deadline.
    let (fixture, deadline) = waiting_deadline().await;
    let unrecorded = deadline.occurrence_ms + 300_000;

    // Act
    let current = is_current(&fixture, &deadline, unrecorded, unrecorded).await;

    // Assert
    assert!(
        !current,
        "an occurrence the due table never recorded was current"
    );
}
