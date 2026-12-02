//! Store counterexamples for route, requester and parent-chain checks (G12, G14, G49).
//!
//! A requester's route, liveness and parent come from the session owner. These tests feed
//! the store a requester the owner does not know, a route naming the requester as its own
//! parent, or a chain record filed under another enrollment, and check that the guard under
//! test refuses it.
use approval_request_protocol::{Raise, RaiseReply};
use central_storage::{CorruptReason, StoreFailure};
use fleet_approvals::{
    ActorApprovalSessionFacts, ApprovalApplyFailure, ApprovalApplyingStore,
    ApprovalHolderAdmission, ApprovalHolderCommand, ApprovalHolderReply, ApprovalHolderScope,
    ApprovalRefusal, ApprovalSession, ApprovalSessionFacts,
};

use super::{
    approval_store_cases::{fixture_with_owner, raise_and_commit, snapshot},
    fixtures::{enrollment, key, provider, session},
    native_approval_store::{FixtureCommittedApply, NativeApprovalStoreFixture},
    native_session_approval_fixture::NativeSessionApprovalFixture,
};

const OUTSTANDING_COUNT: &str =
    include_str!("../../src/queries/read_outstanding_approval_count.sql");

#[tokio::test]
async fn a_requester_without_a_route_is_refused_before_its_liveness_is_read() {
    // Arrange: the session owner has no record of this requester.
    let (fixture, holder, _) = fixture_with_owner().await;
    let unknown = session(&holder.run.enrollment, 0xa201);
    let request = provider(&key(&holder.run, 1), &unknown, "No route");
    let before = snapshot(&fixture).await;

    // Act
    let (reply, evidence) = raise_and_commit(&fixture, &holder, &request).await;

    // Assert
    assert_eq!(reply, RaiseReply::SessionEnded {});
    assert_eq!(evidence.session_route_reads, [unknown]);
    assert!(
        evidence.session_liveness_reads.is_empty(),
        "a requester without a route was looked up for liveness: {:?}",
        evidence.session_liveness_reads
    );
    assert!(evidence.sql_writes.is_empty());
    assert_eq!(snapshot(&fixture).await, before);
}

/// Raises `raise` through the production session facts on the fixture's database.
async fn raise_with_actor_sessions(
    fixture: &NativeApprovalStoreFixture,
    holder: &ApprovalHolderScope,
    raise: &Raise,
) -> Result<FixtureCommittedApply<ApprovalHolderReply>, ApprovalApplyFailure> {
    let (committed, _) = fixture
        .apply_on_loan(None, async |transaction, commit, ids| {
            let mut store = ApprovalApplyingStore::new(
                &commit,
                transaction,
                &ActorApprovalSessionFacts,
                &fixture.clock,
                ids,
            );
            let reply = store
                .apply_holder_command(
                    &ApprovalHolderAdmission::for_fixture_scope(holder),
                    ApprovalHolderCommand::Raise(Box::new(raise.clone())),
                )
                .await?;
            Ok((reply, store.finish_effects()))
        })
        .await;
    committed.map(NativeApprovalStoreFixture::fixture_reply)
}

#[tokio::test]
async fn the_session_owner_refuses_an_unknown_requester_as_ended() {
    // Arrange: Central's session records do not contain this requester.
    let (fixture, holder, _) = fixture_with_owner().await;
    let unknown = session(&holder.run.enrollment, 0xa202);
    let request = provider(&key(&holder.run, 1), &unknown, "Unknown to Central");
    let before = snapshot(&fixture).await;

    // Act
    let reply = raise_with_actor_sessions(&fixture, &holder, &request).await;

    // Assert
    assert!(
        matches!(
            &reply,
            Ok(committed)
                if committed.reply == ApprovalHolderReply::Raised(RaiseReply::SessionEnded {})
        ),
        "an unknown requester was not refused as ended: {reply:?}"
    );
    assert_eq!(snapshot(&fixture).await, before);
}

#[tokio::test]
async fn a_requester_routed_to_itself_is_refused_before_capacity_is_read() {
    // Arrange: the session owner records the requester as its own parent.
    let (fixture, holder, requester) = fixture_with_owner().await;
    fixture
        .store_session(&holder.organization_id, &requester, Some(&requester), true)
        .await;
    let request = provider(&key(&holder.run, 1), &requester, "Own parent");
    let before = snapshot(&fixture).await;

    // Act
    let (reply, evidence) = fixture
        .apply(None, async |store| {
            store
                .apply_holder_command(
                    &ApprovalHolderAdmission::for_fixture_scope(&holder),
                    ApprovalHolderCommand::Raise(Box::new(request.clone())),
                )
                .await
        })
        .await;

    // Assert
    assert!(
        matches!(
            reply,
            Err(ApprovalApplyFailure::Lifecycle(
                ApprovalRefusal::InvalidInitialRoute
            ))
        ),
        "{reply:?}"
    );
    assert!(
        !evidence.sql_reads.contains(&OUTSTANDING_COUNT),
        "a requester routed to itself was admitted to the capacity count"
    );
    assert_eq!(snapshot(&fixture).await, before);
}

#[tokio::test]
async fn a_chain_record_filed_under_another_enrollment_is_corrupt() {
    // Arrange: Central records this session id under the holder's enrollment, not this one.
    let fixture = NativeSessionApprovalFixture::open().await;
    let misplaced = ApprovalSession {
        enrollment: enrollment(0xa221, 0xa222),
        session_id: fixture.requester.session_id.clone(),
    };

    // Act
    let (outcome, _) = fixture
        .store
        .apply_on_loan(None, async |loan, _, _| {
            Ok(ActorApprovalSessionFacts
                .next_approval_parent(loan, &misplaced)
                .await)
        })
        .await;

    // Assert
    let (_, parent) = outcome.unwrap();
    assert!(
        matches!(
            &parent,
            Err(StoreFailure::Corrupt {
                reason: CorruptReason::BadValue { column },
            }) if column == "actor_machine_sessions.approval_chain_scope"
        ),
        "a chain record filed under another enrollment was followed: {parent:?}"
    );
}
