//! Store counterexamples for parent notices and the first session read
//! (guard map G56, G57, G58).
//!
//! A parent destination's notice is recovered for its own machine and organization, an
//! expired notice ends its request once per page, and a first read marks it read exactly
//! once. These tests change one destination cell as it is read, present the store with
//! another organization's transaction, or list one expired notice twice on a loan whose
//! request reads cannot see the page's own expiry, so only the guard under test refuses.
use central_storage::{CorruptReason, SqlValue, StoreFailure};
use fleet_approvals::{
    ActorApprovalSessionFacts, ApprovalApplyFailure, ApprovalApplyingStore, ApprovalNoticeRecovery,
    SessionReadApply,
};

use super::{
    approval_atomicity_session::apply_session,
    fixtures::{HOUR, enrollment, time},
    foreign_organization::{ForeignOrganization, other_organization},
    native_approval_store::ReadCellFault,
    native_session_approval_fixture::NativeSessionApprovalFixture,
    tampered_loan::TamperedLoan,
};

const DESTINATIONS: &str = include_str!("../../src/queries/read_approval_destinations.sql");
const NOTICES: &str = include_str!("../../src/queries/read_approval_notices.sql");
const REQUEST: &str = include_str!("../../src/queries/read_approval_due_subject.sql");

#[tokio::test]
async fn a_notice_listed_twice_on_one_page_expires_its_request_once() {
    // Arrange: one unread notice past its deadline, listed twice on the page; every re-read
    // of its request answers with the first, still-waiting read.
    let fixture = NativeSessionApprovalFixture::open().await;
    fixture.raise(1).await;
    fixture.store.clock.set_millis(HOUR);

    // Act
    let (recovered, _) = fixture
        .store
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut tampered = TamperedLoan::new(loan)
                .repeating_last_row(NOTICES, 0)
                .answering_from_first_read(REQUEST);
            let mut store = ApprovalApplyingStore::new(
                &commit,
                &mut tampered,
                &ActorApprovalSessionFacts,
                &fixture.store.clock,
                ids,
            );
            let page = store
                .recover_machine_notices(&fixture.machine, None)
                .await
                .map(|_| ());
            drop(store.finish_effects());
            Ok(page)
        })
        .await;

    // Assert
    let recovered = recovered.and_then(|(_, page)| page);
    assert!(
        recovered.is_ok(),
        "a request listed twice on one notice page was expired twice: {recovered:?}"
    );
}

fn notice_scope_is_corrupt<T: std::fmt::Debug>(result: &Result<T, ApprovalApplyFailure>) -> bool {
    matches!(
        result,
        Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
            reason: CorruptReason::BadValue { column },
        })) if column == "approval_request_destinations.notice_scope"
    )
}

/// Recovers the fixture machine's notices, with `fault` applied to the applying loan.
async fn recover_with_fault(
    fixture: &NativeSessionApprovalFixture,
    fault: ReadCellFault,
) -> Result<(), ApprovalApplyFailure> {
    fixture
        .store
        .apply_on_loan_with_read_fault(fault, async |loan, commit, ids| {
            let mut store = ApprovalApplyingStore::new(
                &commit,
                loan,
                &ActorApprovalSessionFacts,
                &fixture.store.clock,
                ids,
            );
            let page: ApprovalNoticeRecovery = store
                .recover_machine_notices(&fixture.machine, None)
                .await?;
            drop((page, store.finish_effects()));
            Ok(())
        })
        .await
        .map(|_| ())
}

#[tokio::test]
async fn a_notice_destination_on_another_machine_is_not_recovered() {
    // Arrange: an unread parent notice whose destination reads back on another machine.
    let fixture = NativeSessionApprovalFixture::open().await;
    fixture.raise(1).await;
    let fault = ReadCellFault::text(
        DESTINATIONS,
        0,
        "session_machine_id",
        enrollment(0xa231, 0xa232).machine_id.as_str(),
    );

    // Act
    let recovered = recover_with_fault(&fixture, fault).await;

    // Assert
    assert!(
        notice_scope_is_corrupt(&recovered),
        "a notice for a destination on another machine was recovered: {recovered:?}"
    );
}

#[tokio::test]
async fn a_notice_destination_under_another_enrollment_is_not_recovered() {
    // Arrange: an unread parent notice whose destination reads back under another enrollment.
    let fixture = NativeSessionApprovalFixture::open().await;
    fixture.raise(1).await;
    let fault = ReadCellFault::text(
        DESTINATIONS,
        0,
        "session_enrollment_id",
        enrollment(0xa233, 0xa234).enrollment_id.as_str(),
    );

    // Act
    let recovered = recover_with_fault(&fixture, fault).await;

    // Assert
    assert!(
        notice_scope_is_corrupt(&recovered),
        "a notice for a destination under another enrollment was recovered: {recovered:?}"
    );
}

#[tokio::test]
async fn a_notice_naming_no_destination_of_its_request_is_not_recovered() {
    // Arrange: the notice row names a destination row its request does not hold.
    let fixture = NativeSessionApprovalFixture::open().await;
    fixture.raise(1).await;
    let fault = ReadCellFault::text(
        NOTICES,
        0,
        "approval_destination_id",
        "019ac19f-aa00-7000-8000-00000000a235",
    );

    // Act
    let recovered = recover_with_fault(&fixture, fault).await;

    // Assert
    assert!(
        notice_scope_is_corrupt(&recovered),
        "a notice naming no destination of its request was recovered: {recovered:?}"
    );
}

#[tokio::test]
async fn notices_are_not_recovered_on_another_organizations_transaction() {
    // Arrange
    let fixture = NativeSessionApprovalFixture::open().await;
    fixture.raise(1).await;

    // Act
    let (recovered, _) = fixture
        .store
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut foreign = ForeignOrganization {
                loan,
                organization: other_organization(),
            };
            let mut store = ApprovalApplyingStore::new(
                &commit,
                &mut foreign,
                &ActorApprovalSessionFacts,
                &fixture.store.clock,
                ids,
            );
            let page = store
                .recover_machine_notices(&fixture.machine, None)
                .await
                .map(|_| ());
            drop(store.finish_effects());
            Ok(page)
        })
        .await;

    // Assert
    let recovered = recovered.unwrap().1;
    assert!(
        notice_scope_is_corrupt(&recovered),
        "notices were recovered on another organization's transaction: {recovered:?}"
    );
}

#[tokio::test]
async fn a_first_read_that_marks_no_destination_rolls_back() {
    // Arrange: the parent has read the request; the next read sees its destination unread.
    let fixture = NativeSessionApprovalFixture::open().await;
    let request = fixture.raise(1).await;
    fixture.store.clock.set_millis(100);
    let (first, _) = apply_session(&fixture, None, async |store, admitted| {
        store.read_for_session(admitted, &request).await
    })
    .await;
    assert!(matches!(first, Ok((_, (SessionReadApply::Applied(_), _)))));
    let fault = ReadCellFault {
        statement: DESTINATIONS,
        skip: 0,
        column: "first_read_at",
        replacement: SqlValue::Null,
    };

    // Act
    let second = fixture
        .store
        .apply_on_loan_with_read_fault(fault, async |loan, commit, ids| {
            let session = fixture
                .authenticate(
                    loan,
                    &mut central_engine_model::Context {
                        now: time(0),
                        ids: &mut *ids,
                    },
                )
                .await?;
            let mut store = ApprovalApplyingStore::new(
                &commit,
                loan,
                &ActorApprovalSessionFacts,
                &fixture.store.clock,
                ids,
            );
            let read = store.read_for_session(&session, &request).await?;
            drop(store.finish_effects());
            Ok(matches!(read, SessionReadApply::Applied(_)))
        })
        .await;

    // Assert
    assert!(
        matches!(second, Err(ApprovalApplyFailure::GuardChanged)),
        "a first read that marked no destination was applied: {:?}",
        second.map(|(_, applied)| applied)
    );
}
