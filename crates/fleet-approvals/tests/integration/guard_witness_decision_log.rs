//! Store counterexamples for replaying a retained decision through the decision log (G42).
//!
//! A replay is admitted by its caller and intent digest, then the retained answer is checked
//! against the recipient asking again, the answer it asks for, and the stored ending. Each test
//! rewrites the retained answer and the ending so they still agree on everything but the one
//! value the guard under test compares.
use approval_request_protocol::RaiseReply;
use central_storage::{CorruptReason, StoreFailure};
use fleet_approvals::{ApprovalApplyFailure, ApprovalDecisionReply};

use super::{
    approval_store_cases::{decide_input, fixture_with_owner, raise_and_commit},
    fixtures::{key, person, provider},
    native_approval_store::NativeApprovalStoreFixture,
};

/// Both the retained answer and the ending name another person as the decider.
const DECIDED_BY_ANOTHER_GIVER: &str = "
UPDATE runtime_request_log
SET answer = replace(answer, '019ac19f-aa00-7000-8000-00000000000b', '019ac19f-aa00-7000-8000-00000000000c');
UPDATE approval_lifecycle_requests
SET ending_json = replace(ending_json, '019ac19f-aa00-7000-8000-00000000000b', '019ac19f-aa00-7000-8000-00000000000c');";

/// Both the retained answer and the ending chose another option than the replay asks for.
const DECIDED_FOR_ANOTHER_ANSWER: &str = r#"
UPDATE runtime_request_log SET answer = replace(answer, '"optionId":1', '"optionId":2');
UPDATE approval_lifecycle_requests
SET ending_json = replace(ending_json, '"kind":"decided","answer":1,', '"kind":"decided","answer":2,');"#;

/// Only the ending names another person as the decider.
const ENDING_BY_ANOTHER_GIVER: &str = "
UPDATE approval_lifecycle_requests
SET ending_json = replace(ending_json, '019ac19f-aa00-7000-8000-00000000000b', '019ac19f-aa00-7000-8000-00000000000c');";

/// Person 11 decides the fixture's request with option 1 under operation 101.
async fn decide(
    fixture: &NativeApprovalStoreFixture,
    organization: &fleet_identity_protocol::OrganizationId,
    request: &approval_request_protocol::ApprovalRequestId,
) -> Result<ApprovalDecisionReply, ApprovalApplyFailure> {
    let (reply, _) = fixture
        .apply(None, async |store| {
            store
                .fixture_decide_approval(organization, person(11), decide_input(request, 101, 1))
                .await
        })
        .await;
    reply.map(|committed| committed.reply)
}

/// Decides a fresh request, applies `tamper`, then replays the same decision.
async fn replay_after(
    label: &str,
    tamper: &'static str,
) -> (
    Result<ApprovalDecisionReply, ApprovalApplyFailure>,
    Vec<String>,
) {
    let (fixture, holder, requester) = fixture_with_owner().await;
    let request = provider(&key(&holder.run, 1), &requester, label);
    assert!(matches!(
        raise_and_commit(&fixture, &holder, &request).await.0,
        RaiseReply::Receipt { .. }
    ));
    assert!(matches!(
        decide(&fixture, &holder.organization_id, request.request_id()).await,
        Ok(ApprovalDecisionReply::SavedDecision { .. })
    ));
    fixture.alter_fixture(tamper).await;
    let stored = fixture
        .inspect_rows(
            "SELECT answer FROM runtime_request_log UNION ALL SELECT ending_json FROM approval_lifecycle_requests",
        )
        .await;
    (
        decide(&fixture, &holder.organization_id, request.request_id()).await,
        stored,
    )
}

fn retained_answer_is_corrupt(
    replay: &Result<ApprovalDecisionReply, ApprovalApplyFailure>,
) -> bool {
    matches!(
        replay,
        Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
            reason: CorruptReason::BadValue { column },
        })) if column == "runtime_request_log.answer"
    )
}

#[tokio::test]
async fn a_retained_decision_by_another_giver_is_not_replayed_to_the_recipient() {
    // Arrange and act
    let (replay, stored) = replay_after("Another giver", DECIDED_BY_ANOTHER_GIVER).await;

    // Assert
    assert!(
        stored.iter().all(|row| row.contains("00000000000c")),
        "the counterexample must rewrite both stored rows: {stored:?}"
    );
    assert!(
        retained_answer_is_corrupt(&replay),
        "a decision retained for another giver was replayed to the recipient: {replay:?}"
    );
}

#[tokio::test]
async fn a_retained_decision_for_another_answer_is_not_replayed() {
    // Arrange and act
    let (replay, stored) = replay_after("Another answer", DECIDED_FOR_ANOTHER_ANSWER).await;

    // Assert
    assert!(
        stored[0].contains(r#""optionId":2"#) && stored[1].contains(r#""answer":2,"#),
        "the counterexample must rewrite both stored answers: {stored:?}"
    );
    assert!(
        retained_answer_is_corrupt(&replay),
        "a decision retained for another answer was replayed for this one: {replay:?}"
    );
}

#[tokio::test]
async fn a_retained_decision_that_disagrees_with_the_ending_is_not_replayed() {
    // Arrange and act
    let (replay, stored) = replay_after("Another ending", ENDING_BY_ANOTHER_GIVER).await;

    // Assert
    assert!(
        stored[1].contains("00000000000c"),
        "the counterexample must rewrite the ending: {stored:?}"
    );
    assert!(
        retained_answer_is_corrupt(&replay),
        "a retained decision was replayed although the ending records another decider: {replay:?}"
    );
}
