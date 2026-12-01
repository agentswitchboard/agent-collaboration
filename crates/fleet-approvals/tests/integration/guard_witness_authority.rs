//! Counterexamples for the end of a holder's authority (guard map G62, G64).
//!
//! A provider session, run or enrollment that ends closes only what it still owns. The
//! store tests end a session that another organization names, or whose settled endings
//! outnumber what its waiting selection can hold; the reducer tests end authority over
//! requests it never owned or whose delivery has already settled.
use approval_request_protocol::{DeliverEndingReply, StopReply};
use central_storage::{CorruptReason, StoreFailure};
use fleet_approvals::{
    ApprovalApplyFailure, ApprovalEvent, ApprovalHolderAdmission, ApprovalRouting, ApprovalState,
    ProviderSessionAvailability,
};

use super::{
    approval_store_cases::{fixture_with_owner, raise_and_commit},
    fixtures::{HOUR, key, provider, provider_stop, setup},
    foreign_organization::other_organization,
    guard_witness_recovery::SETTLED_ENDINGS,
    guard_witness_reducer::{raise_event, timed_out, transition, unproven_call},
};

#[tokio::test]
async fn ending_a_session_another_organization_names_looks_nothing_up() {
    // Arrange
    let (fixture, _, requester) = fixture_with_owner().await;

    // Act
    let (ended, evidence) = fixture
        .apply(None, async |store| {
            store
                .end_approval_session(&other_organization(), &requester)
                .await
        })
        .await;

    // Assert
    assert!(ended.is_ok());
    assert!(
        evidence.session_liveness_reads.is_empty() && evidence.sql_reads.is_empty(),
        "a session another organization names was looked up: {:?}, {:?}",
        evidence.session_liveness_reads,
        evidence.sql_reads
    );
}

#[tokio::test]
async fn ending_a_session_selects_only_its_waiting_requests() {
    // Arrange: the session holds 257 settled endings and nothing waiting.
    let (fixture, holder, requester) = fixture_with_owner().await;
    let request = provider(&key(&holder.run, 1), &requester, "Settled before the end");
    assert!(matches!(
        raise_and_commit(&fixture, &holder, &request).await.0,
        approval_request_protocol::RaiseReply::Receipt { .. }
    ));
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
    fixture
        .store_session(&holder.organization_id, &requester, None, false)
        .await;

    // Act
    let (ended, _) = fixture
        .apply(None, async |store| {
            store
                .end_approval_session(&holder.organization_id, &requester)
                .await
        })
        .await;

    // Assert
    let ended = ended.map(|committed| committed.reply);
    assert!(
        !matches!(
            &ended,
            Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
                reason: CorruptReason::BadValue { column },
            })) if column == "approval_requests.selection_limit"
        ) && ended.is_ok(),
        "ending a session selected its settled endings: {ended:?}"
    );
}

#[test]
fn a_session_end_leaves_an_unproven_call_no_session_requested() {
    // Arrange
    let (_, run, _, _) = setup();
    let approval_key = key(&run, 1);
    let (waiting, _) = transition(
        &ApprovalState::Unraised,
        raise_event(
            &approval_key,
            unproven_call(&approval_key, &run),
            ApprovalRouting::Owner,
            ProviderSessionAvailability::SessionFree,
        ),
        0,
    )
    .expect("an owner-routed unproven call is admitted");

    // Act
    let ended = transition(&waiting, ApprovalEvent::SessionEnded, 1);

    // Assert
    assert!(
        matches!(&ended, Ok((next, effects)) if next == &waiting && effects.is_empty()),
        "a session end ended an unproven call that no session requested: {ended:?}"
    );
}

#[test]
fn a_run_retirement_leaves_a_received_delivery_alone() {
    // Arrange: the holder has received the timed-out ending.
    let (_, run, requester, _) = setup();
    let approval_key = key(&run, 1);
    let (ended, frame) = timed_out(
        &approval_key,
        provider(&approval_key, &requester, "Received before retirement"),
        ProviderSessionAvailability::Live,
    );
    let (received, _) = transition(
        &ended,
        ApprovalEvent::DeliveryReply {
            key: approval_key,
            request: Box::new(frame),
            reply: DeliverEndingReply::Received {},
        },
        HOUR + 1,
    )
    .expect("the holder receives the ending");

    // Act
    let (next, effects) = transition(&received, ApprovalEvent::RunRetired, HOUR + 2)
        .expect("a retirement is applied to every outstanding request");

    // Assert
    assert_eq!(
        next, received,
        "a run retirement closed a delivery the holder already received"
    );
    assert!(effects.is_empty());
}
