//! Store counterexamples for replaying a retained decision or pass-on (G42, G46).
//!
//! A replay is admitted by its caller and intent digest, then its retained answer is
//! checked against the request as it now stands. Each test rewrites the retained answer or
//! the stored ending so only the guard under test can tell they disagree.
use approval_request_protocol::{PassOnApprovalReply, RaiseReply};
use central_storage::{CorruptReason, StoreFailure};
use fleet_approvals::{ApprovalApplyFailure, ApprovalDecisionReply};

use super::{
    approval_atomicity_session::{apply_session, forward},
    approval_store_cases::{decide_input, fixture_with_owner, raise_and_commit},
    fixtures::{HOUR, key, person, provider},
    native_approval_store::NativeApprovalStoreFixture,
    native_session_approval_fixture::NativeSessionApprovalFixture,
};

fn corrupt_column<T: std::fmt::Debug>(
    result: &Result<T, ApprovalApplyFailure>,
    column: &str,
) -> bool {
    matches!(
        result,
        Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
            reason: CorruptReason::BadValue { column: found },
        })) if found == column
    )
}

/// A person decides the fixture's request with `operation` and `choice`.
async fn person_decides(
    fixture: &NativeApprovalStoreFixture,
    organization: &fleet_identity_protocol::OrganizationId,
    request: &approval_request_protocol::ApprovalRequestId,
    operation: u16,
    choice: u8,
) -> Result<ApprovalDecisionReply, ApprovalApplyFailure> {
    let (reply, _) = fixture
        .apply(None, async |store| {
            store
                .fixture_decide_approval(
                    organization,
                    person(11),
                    decide_input(request, operation, choice),
                )
                .await
        })
        .await;
    reply.map(|committed| committed.reply)
}

#[tokio::test]
async fn a_retained_too_late_answer_for_a_decided_request_is_corrupt() {
    // Arrange: the request was decided, but its retained answer now says too late.
    let (fixture, holder, requester) = fixture_with_owner().await;
    let request = provider(&key(&holder.run, 1), &requester, "Too late replay");
    assert!(matches!(
        raise_and_commit(&fixture, &holder, &request).await.0,
        RaiseReply::Receipt { .. }
    ));
    let decided = person_decides(
        &fixture,
        &holder.organization_id,
        request.request_id(),
        101,
        1,
    )
    .await;
    assert!(matches!(
        decided,
        Ok(ApprovalDecisionReply::SavedDecision { .. })
    ));
    fixture
        .alter_fixture("UPDATE runtime_request_log SET answer = '{\"kind\":\"tooLate\"}'")
        .await;

    // Act
    let replay = person_decides(
        &fixture,
        &holder.organization_id,
        request.request_id(),
        101,
        1,
    )
    .await;

    // Assert
    assert!(
        corrupt_column(&replay, "runtime_request_log.answer"),
        "a too-late answer was replayed for a decided request: {replay:?}"
    );
}

#[tokio::test]
async fn a_retained_standing_answer_that_no_longer_matches_the_ending_is_corrupt() {
    // Arrange: a second decision retains the standing first decision, then the stored
    // ending changes its chosen option.
    let (fixture, holder, requester) = fixture_with_owner().await;
    let request = provider(&key(&holder.run, 1), &requester, "Standing replay");
    assert!(matches!(
        raise_and_commit(&fixture, &holder, &request).await.0,
        RaiseReply::Receipt { .. }
    ));
    let organization = &holder.organization_id;
    let first = person_decides(&fixture, organization, request.request_id(), 101, 1).await;
    assert!(matches!(
        first,
        Ok(ApprovalDecisionReply::SavedDecision { .. })
    ));
    let standing = person_decides(&fixture, organization, request.request_id(), 102, 2).await;
    assert!(matches!(
        standing,
        Ok(ApprovalDecisionReply::Standing { .. })
    ));
    fixture
        .alter_fixture(
            "UPDATE approval_lifecycle_requests
             SET ending_json = replace(ending_json, '\"answer\":1', '\"answer\":2')",
        )
        .await;

    // Act
    let replay = person_decides(&fixture, organization, request.request_id(), 102, 2).await;

    // Assert
    assert!(
        corrupt_column(&replay, "runtime_request_log.answer"),
        "a standing answer was replayed after the ending changed: {replay:?}"
    );
}

#[tokio::test]
async fn a_retained_standing_answer_for_a_timed_out_request_is_corrupt() {
    // Arrange: a late decision times the request out; its retained answer is rewritten to a
    // standing answer whose view is exactly the timeout's own view.
    let (fixture, holder, requester) = fixture_with_owner().await;
    let request = provider(&key(&holder.run, 1), &requester, "Timed out standing");
    assert!(matches!(
        raise_and_commit(&fixture, &holder, &request).await.0,
        RaiseReply::Receipt { .. }
    ));
    let organization = &holder.organization_id;
    fixture.clock.set_millis(HOUR);
    let late = person_decides(&fixture, organization, request.request_id(), 101, 1).await;
    assert!(matches!(late, Ok(ApprovalDecisionReply::TooLate {})));
    fixture
        .alter_fixture(
            r#"UPDATE runtime_request_log SET answer = '{"kind":"standing","ending":{"kind":"providerApproval","ending":{"kind":"standing","ending":{"kind":"timedOut"}}}}'"#,
        )
        .await;
    let retained = fixture
        .inspect_rows("SELECT answer FROM runtime_request_log")
        .await;
    assert!(
        retained.len() == 1 && retained[0].contains(r#""kind":"standing""#),
        "the counterexample must retain a standing answer: {retained:?}"
    );

    // Act
    let replay = person_decides(&fixture, organization, request.request_id(), 101, 1).await;

    // Assert
    assert!(
        corrupt_column(&replay, "runtime_request_log.answer"),
        "a standing answer was replayed for a request that timed out: {replay:?}"
    );
}

#[tokio::test]
async fn a_retained_pass_on_that_no_longer_matches_the_request_is_corrupt() {
    // Arrange: the parent passed the request on; its retained answer now says too late.
    let fixture = NativeSessionApprovalFixture::open().await;
    let input = forward(&fixture.raise(1).await);
    let (passed, _) = apply_session(&fixture, None, async |store, admitted| {
        store.pass_on_as_session(admitted, input.clone()).await
    })
    .await;
    let (proof, (reply, _)) = passed.unwrap();
    assert!(matches!(
        reply.take_fixture_reply(&proof).unwrap(),
        PassOnApprovalReply::PassedOn { .. }
    ));
    fixture
        .store
        .alter_fixture("UPDATE runtime_request_log SET answer = '{\"kind\":\"tooLate\"}'")
        .await;

    // Act
    let (replay, _) = apply_session(&fixture, None, async |store, admitted| {
        store.pass_on_as_session(admitted, input.clone()).await
    })
    .await;

    // Assert
    let replay = replay.map(|(proof, (reply, _))| reply.take_fixture_reply(&proof).unwrap());
    assert!(
        corrupt_column(&replay, "runtime_request_log.pass_on_answer"),
        "a retained pass-on that no longer matches the request was replayed: {replay:?}"
    );
}
