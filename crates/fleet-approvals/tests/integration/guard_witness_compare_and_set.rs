//! Store counterexamples for the SQL comparisons behind approval writes
//! (guard map G77, G80, G81, G82, G83, G84, G88, G89).
//!
//! Under one applying transaction a row read is the row written, so each comparison in a
//! write only differs from what Rust read when the read is wrong. Each test stores one cell
//! the command would not expect, and has the read report the value it would expect: Rust
//! plans its write from the reported value, and only the SQL comparison (and the expected
//! row count that rejects its empty write) keeps the stale plan from being applied.
use approval_request_protocol::{DeliverEndingReply, PassOnReply, RegisterRunReply};
use central_storage::{SafeInteger, SqlValue};
use fleet_approvals::{
    ApprovalApplyFailure, ApprovalHolderAdmission, ApprovalHolderCommand, ApprovalHolderScope,
    ApprovalRun,
};

use super::{
    approval_atomicity_erasure_cleanup::{due_work, stop_waiting},
    approval_atomicity_raise_stop::waiting_approval,
    approval_store_cases::{first_holder, register},
    fixtures::{HOUR, key, provider, router_run, session, time},
    native_approval_store::{NativeApprovalStoreFixture, ReadCellFault},
};

const DUE_SUBJECT: &str = include_str!("../../src/queries/read_approval_due_subject.sql");
const LAST_RUN: &str = include_str!("../../src/queries/read_last_approval_run.sql");
const RUN: &str = include_str!("../../src/queries/read_approval_run.sql");

fn guard_changed<T>(result: &Result<T, ApprovalApplyFailure>) -> bool {
    matches!(result, Err(ApprovalApplyFailure::GuardChanged))
}

pub(super) fn replacement_of(holder: &ApprovalHolderScope, run: u16) -> ApprovalHolderScope {
    ApprovalHolderScope {
        organization_id: holder.organization_id.clone(),
        run: ApprovalRun {
            enrollment: holder.run.enrollment.clone(),
            router_run: router_run(run),
        },
    }
}

async fn register_with_fault(
    fixture: &NativeApprovalStoreFixture,
    holder: &ApprovalHolderScope,
    fault: ReadCellFault,
) -> Result<RegisterRunReply, ApprovalApplyFailure> {
    let (reply, _) = fixture
        .apply_with_read_fault(fault, async |store| {
            store
                .register_approval_run(&ApprovalHolderAdmission::for_fixture_scope(holder))
                .await
        })
        .await;
    reply.map(|committed| committed.reply)
}

/// A request that has ended and whose erasure is due, with the clock at that due time.
pub(super) async fn ended_request_due() -> (NativeApprovalStoreFixture, central_engine_model::DueRow)
{
    let (fixture, holder, _, raise, _) = waiting_approval("Ending to erase").await;
    stop_waiting(&fixture, &holder, &raise).await;
    let due = due_work(&fixture, "").await;
    fixture.clock.set_millis(due.effective_due_ms);
    (fixture, due)
}

pub(super) async fn apply_due_with_fault(
    fixture: &NativeApprovalStoreFixture,
    due: &central_engine_model::DueRow,
    fault: ReadCellFault,
) -> Result<(), ApprovalApplyFailure> {
    let (applied, _) = fixture
        .apply_with_read_fault(fault, async |store| {
            store
                .apply_approval_due_work(&due.key, time(due.occurrence_ms))
                .await
        })
        .await;
    applied.map(|committed| committed.reply)
}

#[tokio::test]
async fn a_first_ending_planned_from_another_waiting_status_changes_no_row() {
    // Arrange: the stored request reads as passed on; its read still reports it pending.
    let (fixture, holder, _, raise, _) = waiting_approval("Stale waiting status").await;
    fixture
        .alter_fixture("UPDATE approval_lifecycle_requests SET waiting_status = 'passed_on'")
        .await;
    let fault = ReadCellFault::text(DUE_SUBJECT, 0, "waiting_status", "pending");

    // Act
    let (stopped, _) = fixture
        .apply_with_read_fault(fault, async |store| {
            store
                .stop_from_holder(
                    &ApprovalHolderAdmission::for_fixture_scope(&holder),
                    super::fixtures::provider_stop(&raise),
                )
                .await
        })
        .await;

    // Assert
    assert!(
        guard_changed(&stopped),
        "a first ending planned from another waiting status was written: {:?}",
        stopped.map(|committed| committed.reply)
    );
}

#[tokio::test]
async fn a_pass_on_planned_from_another_waiting_status_changes_no_row() {
    // Arrange: a request waiting on a parent session, stored as already passed on.
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    let holder = first_holder();
    register(&fixture, &holder).await;
    let parent = session(&holder.run.enrollment, 0xa261);
    let requester = session(&holder.run.enrollment, 0xa262);
    fixture
        .store_session(&holder.organization_id, &parent, None, true)
        .await;
    fixture
        .store_session(&holder.organization_id, &requester, Some(&parent), true)
        .await;
    let request = key(&holder.run, 1);
    let (raised, _) = fixture
        .apply(None, async |store| {
            store
                .apply_holder_command(
                    &ApprovalHolderAdmission::for_fixture_scope(&holder),
                    ApprovalHolderCommand::Raise(Box::new(provider(
                        &request,
                        &requester,
                        "Stale pass-on",
                    ))),
                )
                .await
        })
        .await;
    assert!(raised.is_ok());
    fixture
        .alter_fixture("UPDATE approval_lifecycle_requests SET waiting_status = 'passed_on'")
        .await;
    let fault = ReadCellFault::text(DUE_SUBJECT, 0, "waiting_status", "pending");

    // Act
    let (passed, _) = fixture
        .apply_with_read_fault(fault, async |store| {
            store
                .fixture_pass_on_approval(
                    &holder.organization_id,
                    parent.clone(),
                    &request.request_id,
                )
                .await
        })
        .await;

    // Assert
    let passed: Result<PassOnReply, _> = passed.map(|committed| committed.reply);
    assert!(
        guard_changed(&passed),
        "a pass-on planned from another waiting status was written: {passed:?}"
    );
}

#[tokio::test]
async fn a_delivery_planned_from_another_delivery_state_changes_no_row() {
    // Arrange: an owed timeout, stored as already closed; its read still reports it owed.
    let (fixture, holder, _, _, _) = waiting_approval("Stale delivery").await;
    let admission = ApprovalHolderAdmission::for_fixture_scope(&holder);
    fixture.clock.set_millis(HOUR);
    let (ending, _) = fixture
        .apply(None, async |store| {
            store.recover_owed_approval_endings(&admission, None).await
        })
        .await;
    let [offer] = ending.unwrap().ending_offers.try_into().unwrap();
    fixture
        .alter_fixture(
            "UPDATE approval_lifecycle_requests SET delivery_state = 'closed_without_receipt'",
        )
        .await;
    let fault = ReadCellFault::text(DUE_SUBJECT, 0, "delivery_state", "owed");

    // Act
    let (delivered, _) = fixture
        .apply_with_read_fault(fault, async |store| {
            store
                .record_holder_delivery(
                    &admission,
                    offer.request.clone(),
                    DeliverEndingReply::NotHeld {},
                )
                .await
        })
        .await;

    // Assert
    assert!(
        guard_changed(&delivered),
        "a delivery planned from another delivery state was written: {:?}",
        delivered.map(|committed| committed.reply)
    );
}

#[tokio::test]
async fn retiring_a_run_that_reads_active_but_is_retired_changes_no_row() {
    // Arrange: the first run is retired when it registers; its read reports it active.
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    let holder = first_holder();
    register(&fixture, &holder).await;
    let (retired, _) = fixture
        .apply(None, async |store| {
            store
                .retire_approval_run(&ApprovalHolderAdmission::for_fixture_scope(&holder))
                .await
        })
        .await;
    assert!(matches!(
        retired.map(|committed| committed.reply),
        Ok(Ok(()))
    ));
    let fault = ReadCellFault {
        statement: LAST_RUN,
        skip: 0,
        column: "retired_at",
        replacement: SqlValue::Null,
    };

    // Act
    let reply = register_with_fault(&fixture, &replacement_of(&holder, 0xa263), fault).await;

    // Assert
    assert!(
        guard_changed(&reply),
        "a retired run was retired again: {reply:?}"
    );
}

#[tokio::test]
async fn erasing_a_request_whose_stored_cutoff_differs_changes_no_row() {
    // Arrange: the stored cutoff is a millisecond later; the read reports the due cutoff.
    let (fixture, due) = ended_request_due().await;
    fixture
        .alter_fixture("UPDATE approval_lifecycle_requests SET erase_after_ms = erase_after_ms + 1")
        .await;
    let fault = ReadCellFault {
        statement: DUE_SUBJECT,
        skip: 0,
        column: "erase_after_ms",
        replacement: SqlValue::Integer(SafeInteger::new(due.occurrence_ms).unwrap()),
    };

    // Act
    let erased = apply_due_with_fault(&fixture, &due, fault).await;

    // Assert
    assert!(
        guard_changed(&erased),
        "a request was erased at a cutoff it does not store: {erased:?}"
    );
}

#[tokio::test]
async fn an_erasure_marker_for_a_retired_run_inserts_no_row() {
    // Arrange: the run is stored retired; its read reports it active.
    let (fixture, due) = ended_request_due().await;
    fixture
        .alter_fixture("UPDATE approval_router_runs SET retired_at = registered_at")
        .await;
    let fault = ReadCellFault {
        statement: RUN,
        skip: 0,
        column: "retired_at",
        replacement: SqlValue::Null,
    };

    // Act
    let erased = apply_due_with_fault(&fixture, &due, fault).await;

    // Assert
    assert!(
        guard_changed(&erased),
        "an erasure marker was inserted for a retired run: {erased:?}"
    );
}

#[tokio::test]
async fn a_run_cannot_take_a_registration_order_already_taken() {
    // Arrange: two runs registered; the last one reads as the first registration.
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    let holder = first_holder();
    register(&fixture, &holder).await;
    let second = replacement_of(&holder, 0xa264);
    let (registered, _) = fixture
        .apply(None, async |store| {
            store
                .register_approval_run(&ApprovalHolderAdmission::for_fixture_scope(&second))
                .await
        })
        .await;
    assert_eq!(registered.unwrap().reply, RegisterRunReply::Registered {});
    let fault = ReadCellFault {
        statement: LAST_RUN,
        skip: 0,
        column: "registration_order",
        replacement: SqlValue::Integer(SafeInteger::new(1).unwrap()),
    };

    // Act
    let reply = register_with_fault(&fixture, &replacement_of(&holder, 0xa265), fault).await;

    // Assert
    assert!(
        matches!(reply, Err(ApprovalApplyFailure::Store(_))),
        "a run took a registration order already taken: {reply:?}"
    );
}

#[tokio::test]
async fn an_enrollment_cannot_hold_two_active_runs() {
    // Arrange: the active run reads as retired at its registration.
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    let holder = first_holder();
    register(&fixture, &holder).await;
    let fault = ReadCellFault::text(LAST_RUN, 0, "retired_at", "1970-01-01T00:00:00.000Z");

    // Act
    let reply = register_with_fault(&fixture, &replacement_of(&holder, 0xa266), fault).await;

    // Assert
    assert!(
        matches!(reply, Err(ApprovalApplyFailure::Store(_))),
        "an enrollment held two active runs: {reply:?}"
    );
}
