//! Store counterexamples for registering, retiring and ending approval runs
//! (guard map G59, G60, G61, G63).
//!
//! Each test sets up runs, enrollments or rows so that the guarded write would either
//! repeat a compare-and-set that already happened, or act on another run or organization.
use approval_request_protocol::{RaiseReply, RegisterRunReply, RunRefusal};
use fleet_approvals::{
    ApprovalApplyFailure, ApprovalEnrollmentScope, ApprovalHolderAdmission, ApprovalHolderScope,
    ApprovalRun,
};

use super::{
    approval_store_cases::{first_holder, raise_and_commit, register},
    fixtures::{enrollment, key, provider, router_run, session},
    foreign_organization::other_organization,
    native_approval_store::{ApprovalTransactionEvidence, NativeApprovalStoreFixture},
};

async fn register_reply(
    fixture: &NativeApprovalStoreFixture,
    holder: &ApprovalHolderScope,
) -> (
    Result<RegisterRunReply, ApprovalApplyFailure>,
    ApprovalTransactionEvidence,
) {
    let (reply, evidence) = fixture
        .apply(None, async |store| {
            store
                .register_approval_run(&ApprovalHolderAdmission::for_fixture_scope(holder))
                .await
        })
        .await;
    (reply.map(|committed| committed.reply), evidence)
}

async fn retire(
    fixture: &NativeApprovalStoreFixture,
    holder: &ApprovalHolderScope,
) -> Result<Result<(), RunRefusal>, ApprovalApplyFailure> {
    let (reply, _) = fixture
        .apply(None, async |store| {
            store
                .retire_approval_run(&ApprovalHolderAdmission::for_fixture_scope(holder))
                .await
        })
        .await;
    reply.map(|committed| committed.reply)
}

async fn end_enrollment(
    fixture: &NativeApprovalStoreFixture,
    scope: &ApprovalEnrollmentScope,
) -> (
    Result<(), ApprovalApplyFailure>,
    ApprovalTransactionEvidence,
) {
    let (reply, evidence) = fixture
        .apply(None, async |store| {
            store.end_approval_enrollment(scope).await
        })
        .await;
    (reply.map(|committed| committed.reply), evidence)
}

fn enrollment_of(holder: &ApprovalHolderScope) -> ApprovalEnrollmentScope {
    ApprovalEnrollmentScope {
        organization_id: holder.organization_id.clone(),
        enrollment: holder.run.enrollment.clone(),
    }
}

fn replacement_of(holder: &ApprovalHolderScope, run: u16) -> ApprovalHolderScope {
    ApprovalHolderScope {
        organization_id: holder.organization_id.clone(),
        run: ApprovalRun {
            enrollment: holder.run.enrollment.clone(),
            router_run: router_run(run),
        },
    }
}

#[tokio::test]
async fn a_run_for_another_organization_is_not_registered() {
    // Arrange: the other organization's enrollment is live in the fixture's records.
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    let foreign = ApprovalHolderScope {
        organization_id: other_organization(),
        run: first_holder().run,
    };
    fixture.store_enrollment(&foreign, "live").await;

    // Act
    let (reply, evidence) = register_reply(&fixture, &foreign).await;

    // Assert
    assert!(
        matches!(reply, Ok(RegisterRunReply::RunNotRegistered {})),
        "a run for another organization was registered: {reply:?}"
    );
    assert!(evidence.sql_writes.is_empty());
}

#[tokio::test]
async fn a_run_for_an_ended_enrollment_is_not_registered() {
    // Arrange
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    let holder = first_holder();
    fixture.store_enrollment(&holder, "ended").await;

    // Act
    let (reply, evidence) = register_reply(&fixture, &holder).await;

    // Assert
    assert!(
        matches!(reply, Ok(RegisterRunReply::EnrollmentEnded {})),
        "a run was registered for an ended enrollment: {reply:?}"
    );
    assert!(evidence.sql_writes.is_empty());
}

#[tokio::test]
async fn a_run_id_already_held_by_another_enrollment_is_not_registered() {
    // Arrange
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    let holder = first_holder();
    register(&fixture, &holder).await;
    let other = ApprovalHolderScope {
        organization_id: holder.organization_id.clone(),
        run: ApprovalRun {
            enrollment: enrollment(0xa241, 0xa242),
            router_run: holder.run.router_run.clone(),
        },
    };
    fixture.store_enrollment(&other, "live").await;

    // Act
    let (reply, evidence) = register_reply(&fixture, &other).await;

    // Assert
    assert!(
        matches!(reply, Ok(RegisterRunReply::RunNotRegistered {})),
        "a run id held by another enrollment was registered again: {reply:?}"
    );
    assert!(evidence.sql_writes.is_empty());
}

#[tokio::test]
async fn a_replacement_run_takes_the_next_registration_order() {
    // Arrange
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    let holder = first_holder();
    register(&fixture, &holder).await;
    let replacement = replacement_of(&holder, 0xa243);

    // Act
    let (reply, _) = register_reply(&fixture, &replacement).await;

    // Assert
    assert!(
        matches!(reply, Ok(RegisterRunReply::Registered {})),
        "a replacement run did not take the next registration order: {reply:?}"
    );
    assert_eq!(
        fixture
            .inspect_rows(
                "SELECT CAST(registration_order AS TEXT) FROM approval_router_runs
                 ORDER BY registration_order"
            )
            .await,
        ["1", "2"]
    );
}

#[tokio::test]
async fn registering_after_a_retired_run_does_not_retire_it_again() {
    // Arrange
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    let holder = first_holder();
    register(&fixture, &holder).await;
    assert!(matches!(retire(&fixture, &holder).await, Ok(Ok(()))));
    let replacement = replacement_of(&holder, 0xa244);

    // Act
    let (reply, _) = register_reply(&fixture, &replacement).await;

    // Assert
    assert!(
        matches!(reply, Ok(RegisterRunReply::Registered {})),
        "registering after a retired run retired it again: {reply:?}"
    );
}

#[tokio::test]
async fn retiring_a_run_leaves_another_runs_waiting_request_alone() {
    // Arrange: a waiting request is moved under the earlier, retired run.
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    let holder = first_holder();
    register(&fixture, &holder).await;
    let requester = session(&holder.run.enrollment, 0xa245);
    fixture
        .store_session(&holder.organization_id, &requester, None, true)
        .await;
    let replacement = replacement_of(&holder, 0xa246);
    assert!(matches!(
        register_reply(&fixture, &replacement).await.0,
        Ok(RegisterRunReply::Registered {})
    ));
    let moved = provider(&key(&replacement.run, 1), &requester, "Moved request");
    assert!(matches!(
        raise_and_commit(&fixture, &replacement, &moved).await.0,
        RaiseReply::Receipt { .. }
    ));
    fixture
        .alter_fixture(
            "UPDATE approval_lifecycle_requests SET router_run_id = '019ac19f-aa00-7000-8000-00000000a103'",
        )
        .await;

    // Act
    let retired = retire(&fixture, &replacement).await;

    // Assert
    assert!(
        matches!(retired, Ok(Ok(()))),
        "retiring a run selected another run's request: {retired:?}"
    );
    assert_eq!(
        fixture
            .inspect_rows("SELECT record_state FROM approval_lifecycle_requests")
            .await,
        ["waiting"]
    );
}

#[tokio::test]
async fn ending_another_organizations_enrollment_writes_nothing() {
    // Arrange: the fixture database holds the other organization's ended enrollment and run.
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    let holder = first_holder();
    register(&fixture, &holder).await;
    let foreign = ApprovalHolderScope {
        organization_id: other_organization(),
        run: holder.run.clone(),
    };
    fixture
        .alter_fixture(
            "UPDATE approval_router_runs SET organization_id = '019ac19f-aa00-7000-8000-00000000a2a0'",
        )
        .await;
    fixture.store_enrollment(&foreign, "ended").await;

    // Act
    let (ended, evidence) = end_enrollment(&fixture, &enrollment_of(&foreign)).await;

    // Assert
    assert!(ended.is_ok());
    assert!(
        evidence.sql_writes.is_empty(),
        "ending another organization's enrollment wrote {:?}",
        evidence.sql_writes
    );
}

#[tokio::test]
async fn ending_an_enrollment_does_not_retire_its_already_retired_run() {
    // Arrange
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    let holder = first_holder();
    register(&fixture, &holder).await;
    assert!(matches!(retire(&fixture, &holder).await, Ok(Ok(()))));
    fixture.store_enrollment(&holder, "ended").await;

    // Act
    let (ended, _) = end_enrollment(&fixture, &enrollment_of(&holder)).await;

    // Assert
    assert!(
        ended.is_ok(),
        "ending an enrollment retired its already retired run again: {ended:?}"
    );
}

#[tokio::test]
async fn ending_an_enrollment_twice_stamps_its_cleanup_once() {
    // Arrange
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    let holder = first_holder();
    register(&fixture, &holder).await;
    fixture.store_enrollment(&holder, "ended").await;
    let (first, _) = end_enrollment(&fixture, &enrollment_of(&holder)).await;
    assert!(first.is_ok());

    // Act
    let (second, evidence) = end_enrollment(&fixture, &enrollment_of(&holder)).await;

    // Assert
    assert!(
        second.is_ok() && evidence.sql_writes.is_empty(),
        "ending an enrollment again stamped its cleanup again: {second:?}, {:?}",
        evidence.sql_writes
    );
}
