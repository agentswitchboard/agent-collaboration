use approval_request_protocol::{
    CancelReason, DeliverEndingRequest, HolderStopCause, ProviderStopCause, Raise, RaiseReply,
    StopReceiptEnding, StopReply, StopRequest,
};
use central_storage::{CorruptReason, StoreFailure};
use fleet_approvals::{
    ApprovalApplyFailure, ApprovalHolderAdmission, ApprovalHolderCommand, ApprovalHolderReply,
    ApprovalHolderScope,
};

use super::{
    approval_store_cases::{fixture_with_owner, raise_and_commit},
    fixtures::{key, provider},
    native_approval_store::{
        ApprovalTransactionEvidence, FixtureCommittedApply, NativeApprovalStoreFixture,
    },
};

#[tokio::test]
async fn a_stop_marker_keeps_its_provider_cause_across_reopens() {
    // Arrange
    let (fixture, holder_scope, requesting_session) = fixture_with_owner().await;
    let raise = provider(
        &key(&holder_scope.run, 1),
        &requesting_session,
        "Provider request",
    );
    let cancelled = StopReply::Stands {
        ending: StopReceiptEnding::Cancelled {
            reason: CancelReason::Stopped {
                cause: HolderStopCause::HolderRefusedLocally,
            },
        },
    };
    let first_stop = local_refusal(&raise);

    // Act
    let (first_reply, first_evidence) =
        apply_stop(&fixture, &holder_scope, first_stop.clone()).await;
    let (replay_reply, replay_evidence) = apply_stop(&fixture, &holder_scope, first_stop).await;
    let (raise_reply, raise_evidence) = raise_and_commit(&fixture, &holder_scope, &raise).await;

    // Assert
    assert_eq!(
        first_reply.unwrap().reply,
        ApprovalHolderReply::Stopped(cancelled.clone())
    );
    assert_eq!(first_evidence.sql_writes.len(), 1);
    assert_eq!(
        replay_reply.unwrap().reply,
        ApprovalHolderReply::Stopped(cancelled)
    );
    assert!(replay_evidence.sql_writes.is_empty());
    assert_eq!(raise_reply, RaiseReply::AlreadyStopped {});
    assert!(raise_evidence.sql_writes.is_empty());
    assert_eq!(
        fixture
            .inspect_rows(
                "SELECT stop_family || ':' || stop_cause FROM approval_lifecycle_requests ORDER BY request_id"
            )
            .await,
        ["provider:holder_refused_locally"],
    );
}

#[tokio::test]
async fn a_stored_stop_marker_outside_the_provider_family_is_corrupt() {
    // Arrange: one marker whose cause is unknown, then one under the retired held-call
    // family (`initiative/D120`).
    let (fixture, holder_scope, requesting_session) = fixture_with_owner().await;
    let raise = provider(
        &key(&holder_scope.run, 1),
        &requesting_session,
        "Provider request",
    );
    let (stopped, _) = apply_stop(&fixture, &holder_scope, local_refusal(&raise)).await;
    assert!(stopped.is_ok());

    for (corruption, column) in [
        (
            "UPDATE approval_lifecycle_requests SET stop_cause='call_withdrawn'",
            "approval_requests.stop_cause",
        ),
        (
            "UPDATE approval_lifecycle_requests SET stop_cause='holder_refused_locally', stop_family='unproven_call'",
            "approval_requests.stop_family",
        ),
    ] {
        fixture.alter_fixture(corruption).await;

        // Act
        let (reply, evidence) = apply_stop(&fixture, &holder_scope, local_refusal(&raise)).await;

        // Assert
        assert!(
            matches!(
                &reply,
                Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
                    reason: CorruptReason::BadValue { column: observed },
                })) if observed == column
            ),
            "{corruption} decoded without a corrupt {column}: {reply:?}"
        );
        assert!(evidence.sql_writes.is_empty());
    }
}

#[tokio::test]
async fn stop_after_raise_persists_the_typed_local_refusal_and_replays_it() {
    // Arrange
    let (fixture, holder_scope, requesting_session) = fixture_with_owner().await;
    let raise = provider(
        &key(&holder_scope.run, 1),
        &requesting_session,
        "Provider request",
    );
    let (raise_reply, _) = raise_and_commit(&fixture, &holder_scope, &raise).await;
    assert!(matches!(raise_reply, RaiseReply::Receipt { .. }));
    let stop_request = local_refusal(&raise);

    // Act
    let (stop_reply, stop_evidence) =
        apply_stop(&fixture, &holder_scope, stop_request.clone()).await;
    let saved_reply = stop_reply.unwrap().reply;
    let (replay_reply, replay_evidence) =
        apply_stop(&fixture, &holder_scope, stop_request.clone()).await;

    // Assert
    assert_eq!(
        saved_reply,
        ApprovalHolderReply::Stopped(StopReply::Stands {
            ending: StopReceiptEnding::Cancelled {
                reason: CancelReason::Stopped {
                    cause: HolderStopCause::HolderRefusedLocally
                },
            },
        })
    );
    assert!(!stop_evidence.sql_writes.is_empty());
    assert_eq!(replay_reply.unwrap().reply, saved_reply);
    assert!(
        replay_evidence.sql_writes.is_empty(),
        "a stop replay that changes no state wrote to the store"
    );
    let stored_endings: Vec<DeliverEndingRequest> = fixture
        .inspect_rows("SELECT ending_json FROM approval_lifecycle_requests ORDER BY request_id")
        .await
        .into_iter()
        .map(|stored| serde_json::from_str(&stored).unwrap())
        .collect();
    assert_eq!(
        stored_endings,
        [DeliverEndingRequest::from_stop(&raise, &stop_request).unwrap()]
    );
    assert_eq!(
        fixture.inspect_rows(
            "SELECT delivery_state FROM approval_lifecycle_requests WHERE stop_family IS NULL AND stop_cause IS NULL ORDER BY request_id"
        ).await,
        ["closed_without_receipt"],
    );
}

fn local_refusal(raise: &Raise) -> StopRequest {
    StopRequest::Provider {
        request_id: raise.request_id().clone(),
        router_run: raise.router_run().clone(),
        contents_digest: raise.contents_digest().unwrap(),
        cause: ProviderStopCause::HolderRefusedLocally,
    }
}

async fn apply_stop(
    fixture: &NativeApprovalStoreFixture,
    holder_scope: &ApprovalHolderScope,
    stop_request: StopRequest,
) -> (
    Result<FixtureCommittedApply<ApprovalHolderReply>, ApprovalApplyFailure>,
    ApprovalTransactionEvidence,
) {
    fixture
        .apply(None, async |store| {
            store
                .apply_holder_command(
                    &ApprovalHolderAdmission::for_fixture_scope(holder_scope),
                    ApprovalHolderCommand::Stop(stop_request),
                )
                .await
        })
        .await
}
