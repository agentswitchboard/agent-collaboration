//! Store counterexamples for the approval logical time and minted row ids
//! (guard map G73, G74, G78).
//!
//! The applying time is a floor that only moves forward over supported times, and a request
//! row id is minted only when a transition changes state. Each test gives one of these a
//! clock, a read or a refused command that only the guard under test handles.
use approval_request_protocol::RaiseReply;
use central_storage::{CorruptReason, SafeInteger, SqlValue, StoreFailure};
use fleet_approvals::{
    ActorApprovalSessionFacts, ApprovalApplyFailure, ApprovalApplyingStore, ApprovalApplyingTime,
    ApprovalHolderAdmission,
};
use fleet_runtime_ports::Clock;

use super::{
    approval_atomicity_raise_stop::waiting_approval,
    approval_store_cases::{first_holder, raise_and_commit, register},
    fixtures::{HOUR, key, provider, session},
    native_approval_store::{NativeApprovalStoreFixture, ReadCellFault},
    tampered_loan::TamperedLoan,
};

const FLOOR: &str = include_str!("../../src/queries/read_approval_applying_time.sql");
const LATEST_OWED: &str = include_str!("../../src/queries/read_latest_owed_cutoff.sql");
/// One millisecond past the last supported engine time.
const UNSUPPORTED_MILLIS: i64 = 9_223_372_036_855;
const RETENTION_MILLIS: i64 = 5_184_000_000;

fn corrupt_column<T>(result: &Result<T, ApprovalApplyFailure>, column: &str) -> bool {
    matches!(
        result,
        Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
            reason: CorruptReason::BadValue { column: found },
        })) if found == column
    )
}

async fn floor(fixture: &NativeApprovalStoreFixture) -> Vec<String> {
    fixture
        .inspect_rows("SELECT CAST(observed_ms AS TEXT) FROM approval_applying_time")
        .await
}

/// Reads and persists the approval time at `millis`, with `fault` applied to the loan.
async fn advance(
    fixture: &NativeApprovalStoreFixture,
    millis: i64,
    fault: Option<ReadCellFault>,
) -> Result<(), ApprovalApplyFailure> {
    fixture.clock.set_millis(millis);
    match fault {
        Some(fault) => {
            fixture
                .apply_on_loan_with_read_fault(fault, async |loan, _, _| {
                    let time = ApprovalApplyingTime::read(loan, fixture.clock.now()).await?;
                    Ok(time.persist(loan).await?)
                })
                .await
        }
        None => {
            fixture
                .apply_on_loan(None, async |loan, _, _| {
                    let time = ApprovalApplyingTime::read(loan, fixture.clock.now()).await?;
                    Ok(time.persist(loan).await?)
                })
                .await
                .0
        }
    }
    .map(|_| ())
}

#[tokio::test]
async fn a_clock_sample_outside_supported_time_is_corrupt() {
    // Arrange
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    fixture.provision_organization().await;

    // Act
    let advanced = advance(&fixture, UNSUPPORTED_MILLIS, None).await;

    // Assert
    assert!(
        corrupt_column(&advanced, "approval_applying_time.observed_ms"),
        "a clock sample outside supported time advanced the floor: {advanced:?}"
    );
}

#[tokio::test]
async fn the_stored_floor_never_moves_back_when_its_read_is_stale() {
    // Arrange: the floor is at 200; its read reports 100 while the clock samples 150.
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    fixture.provision_organization().await;
    advance(&fixture, 200, None).await.unwrap();
    let fault = ReadCellFault {
        statement: FLOOR,
        skip: 0,
        column: "observed_ms",
        replacement: SqlValue::Integer(SafeInteger::new(100).unwrap()),
    };

    // Act
    let advanced = advance(&fixture, 150, Some(fault)).await;

    // Assert
    assert!(advanced.is_ok(), "{advanced:?}");
    assert_eq!(
        floor(&fixture).await,
        ["200"],
        "the approval time floor moved back"
    );
}

#[tokio::test]
async fn an_owed_ending_observed_before_its_cutoff_is_corrupt() {
    // Arrange: an owed timeout past its cutoff, whose observation reports a recent ending.
    let (fixture, holder, _, _, _) = waiting_approval("Owed past cutoff").await;
    let admission = ApprovalHolderAdmission::for_fixture_scope(&holder);
    fixture.clock.set_millis(HOUR);
    let (recovered, _) = fixture
        .apply(None, async |store| {
            store.recover_owed_approval_endings(&admission, None).await
        })
        .await;
    assert_eq!(recovered.unwrap().ending_offers.len(), 1);
    fixture.clock.set_millis(HOUR + RETENTION_MILLIS + 1);
    let fault = ReadCellFault::text(LATEST_OWED, 0, "ended_at", "1970-03-02T01:00:00.000Z");

    // Act
    let (recovered, _) = fixture
        .apply_with_read_fault(fault, async |store| {
            store.recover_owed_approval_endings(&admission, None).await
        })
        .await;

    // Assert
    let recovered = recovered.map(|committed| committed.reply);
    assert!(
        corrupt_column(&recovered, "approval_requests.owed_cutoff"),
        "an owed ending observed before its cutoff was accepted: {recovered:?}"
    );
}

#[tokio::test]
async fn two_latest_owed_cutoff_rows_are_corrupt() {
    // Arrange: an owed timeout past its cutoff, whose observation returns its row twice.
    let (fixture, holder, _, _, _) = waiting_approval("Two latest owed").await;
    let admission = ApprovalHolderAdmission::for_fixture_scope(&holder);
    fixture.clock.set_millis(HOUR);
    let (recovered, _) = fixture
        .apply(None, async |store| {
            store.recover_owed_approval_endings(&admission, None).await
        })
        .await;
    assert_eq!(recovered.unwrap().ending_offers.len(), 1);
    fixture.clock.set_millis(HOUR + RETENTION_MILLIS + 1);

    // Act
    let (observed, _) = fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut tampered = TamperedLoan::new(loan).repeating_last_row(LATEST_OWED, 0);
            let mut store = ApprovalApplyingStore::new(
                &commit,
                &mut tampered,
                &ActorApprovalSessionFacts,
                &fixture.clock,
                ids,
            );
            let recovered = store
                .recover_owed_approval_endings(&admission, None)
                .await
                .map(|_| ());
            drop(store.finish_effects());
            Ok(recovered)
        })
        .await;

    // Assert
    let observed = observed.and_then(|(_, recovered)| recovered);
    assert!(
        corrupt_column(&observed, "approval_requests.owed_cutoff"),
        "two latest owed cutoff rows were accepted: {observed:?}"
    );
}

/// Raises one request in a fresh fixture, after a raise refused because its requester
/// has ended when `refused_first`, and returns the stored row id.
async fn raised_row_id(refused_first: bool) -> Vec<String> {
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    let holder = first_holder();
    register(&fixture, &holder).await;
    let ended = session(&holder.run.enrollment, 0xa2a1);
    let live = session(&holder.run.enrollment, 0xa2a2);
    fixture
        .store_session(&holder.organization_id, &ended, None, false)
        .await;
    fixture
        .store_session(&holder.organization_id, &live, None, true)
        .await;
    if refused_first {
        let refused = provider(&key(&holder.run, 1), &ended, "Refused raise");
        assert_eq!(
            raise_and_commit(&fixture, &holder, &refused).await.0,
            RaiseReply::SessionEnded {}
        );
    }
    let saved = provider(&key(&holder.run, 2), &live, "Saved raise");
    assert!(matches!(
        raise_and_commit(&fixture, &holder, &saved).await.0,
        RaiseReply::Receipt { .. }
    ));
    fixture
        .inspect_rows("SELECT approval_row_id FROM approval_lifecycle_requests")
        .await
}

#[tokio::test]
async fn a_refused_raise_mints_no_request_row_id() {
    // Arrange
    let expected = raised_row_id(false).await;

    // Act
    let after_refusal = raised_row_id(true).await;

    // Assert
    assert_eq!(
        after_refusal, expected,
        "a refused raise minted a request row id"
    );
}
