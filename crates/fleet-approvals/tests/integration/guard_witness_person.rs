//! Store counterexamples for a person's decision (guard map G33, G38).
//!
//! A replay is admitted by its caller and intent digest. The retained answer is then checked
//! against the asking person and against the stored ending. Each test changes stored data so
//! the other checks still agree and only the guard under test refuses the replay. The actor
//! repository is driven on a transaction that belongs to another organization.
use central_storage::{CorruptReason, StoreFailure};
use fleet_actor_identity::PersonActorRepository;
use fleet_approvals::{ApprovalApplyFailure, ApprovalCommitProof, PersonApprovalStoreOutput};
use fleet_signin::approval_person_commands::{ApprovalDecideRequest, ApprovalPersonOperation};
use fleet_signin::person_proof::PersonSocketAttachment;
use fleet_signin::{AdmittedApprovalPersonOperation, admit_person_link_approval};

use super::{
    approval_atomicity_person::{apply_person, decision_reply, person_attachment},
    approval_atomicity_raise_stop::waiting_approval,
    fixtures::{answer, operation_id, time},
    foreign_organization::{ForeignOrganization, other_organization},
    native_approval_store::NativeApprovalStoreFixture,
};

/// The deciding person's existing actor mapping.
const PERSON_ACTOR: &str = "
INSERT INTO actor_identities (actor_id, actor_kind, created_at, updated_at)
VALUES ('019ac19f-aa00-7000-8000-00000000a183', 'person', '1970-01-01T00:00:00+00:00', '1970-01-01T00:00:00+00:00');
INSERT INTO actor_persons VALUES
('019ac19f-aa00-7000-8000-00000000a183', '019ac19f-aa00-7000-8000-00000000000b', '1970-01-01T00:00:00+00:00', '1970-01-01T00:00:00+00:00');";

/// Rewrites the deciding person to another person in both the retained answer and the ending.
const DECIDED_BY_ANOTHER_PERSON: &str = "
UPDATE runtime_request_log
SET answer = replace(answer, '019ac19f-aa00-7000-8000-00000000000b', '019ac19f-aa00-7000-8000-00000000000c');
UPDATE approval_requests
SET ending_json = replace(ending_json, '019ac19f-aa00-7000-8000-00000000000b', '019ac19f-aa00-7000-8000-00000000000c');";

/// Points the stored ending at another decision operation.
const DECIDED_BY_ANOTHER_OPERATION: &str = "
UPDATE approval_requests SET decided_operation_id = '019ac19f-aa00-7000-8000-00000000a1ff'";

type Applied = Result<(ApprovalCommitProof, PersonApprovalStoreOutput), ApprovalApplyFailure>;

/// One person decides a waiting request; returns the fixture and the exact retry.
async fn decided(
    label: &'static str,
) -> (
    NativeApprovalStoreFixture,
    PersonSocketAttachment,
    ApprovalPersonOperation,
) {
    let (fixture, holder, _, raise, _) = waiting_approval(label).await;
    let attachment = person_attachment(&fixture, &holder).await;
    fixture.alter_fixture(PERSON_ACTOR).await;
    let command = ApprovalPersonOperation::Decide(ApprovalDecideRequest {
        organization: holder.organization_id.clone(),
        request_id: raise.request_id().clone(),
        operation_id: operation_id(101),
        answer: answer(1),
    });
    let (first, _) = apply_person(&fixture, None, &attachment, &command).await;
    assert!(matches!(
        decision_reply(first.unwrap()).0,
        approval_request_protocol::ApprovalDecideReply::SavedDecision { .. }
    ));
    (fixture, attachment, command)
}

fn retained_answer_is_corrupt(replay: &Applied) -> bool {
    matches!(
        replay,
        Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
            reason: CorruptReason::BadValue { column },
        })) if column == "runtime_request_log.answer"
    )
}

#[tokio::test]
async fn a_retained_decision_by_another_person_is_not_replayed_to_the_asker() {
    // Arrange: the log and the ending both say another person decided.
    let (fixture, attachment, command) = decided("Replay to another person").await;
    fixture.alter_fixture(DECIDED_BY_ANOTHER_PERSON).await;

    // Act
    let (replay, evidence) = apply_person(&fixture, None, &attachment, &command).await;

    // Assert
    assert!(
        retained_answer_is_corrupt(&replay),
        "a decision retained for another person was replayed to the asker: {:?}",
        replay.map(decision_reply)
    );
    assert!(evidence.sql_writes.is_empty());
}

#[tokio::test]
async fn a_retained_decision_for_another_operation_than_the_ending_is_corrupt() {
    // Arrange: the ending names a different decision operation than the retained one.
    let (fixture, attachment, command) = decided("Replay another operation").await;
    fixture.alter_fixture(DECIDED_BY_ANOTHER_OPERATION).await;

    // Act
    let (replay, evidence) = apply_person(&fixture, None, &attachment, &command).await;

    // Assert
    assert!(
        retained_answer_is_corrupt(&replay),
        "a retained decision was replayed although the ending names another operation: {:?}",
        replay.map(decision_reply)
    );
    assert!(evidence.sql_writes.is_empty());
}

#[tokio::test]
async fn a_person_actor_is_not_resolved_on_another_organizations_transaction() {
    // Arrange: a person admitted for this organization, and a transaction for another.
    let (fixture, holder, _, raise, _) = waiting_approval("Foreign actor mint").await;
    let attachment = person_attachment(&fixture, &holder).await;
    let command = ApprovalPersonOperation::Decide(ApprovalDecideRequest {
        organization: holder.organization_id.clone(),
        request_id: raise.request_id().clone(),
        operation_id: operation_id(102),
        answer: answer(1),
    });
    let other = other_organization();

    // Act
    let (outcome, _) = fixture
        .apply_on_loan(None, async |loan, _commit, ids| {
            let admitted = admit_person_link_approval(&attachment, command.clone(), loan)
                .await?
                .expect("the person must be admitted on the applying loan");
            let AdmittedApprovalPersonOperation::Decide(command) = admitted else {
                panic!("expected an admitted decision");
            };
            let (loan, facts) = command.into_application();
            let mut foreign = ForeignOrganization {
                loan,
                organization: other.clone(),
            };
            Ok(PersonActorRepository::new(&mut foreign)
                .resolve_or_mint(facts.identity(), time(0), ids)
                .await)
        })
        .await;

    // Assert
    let (_, resolved) = outcome.unwrap();
    assert!(
        matches!(resolved, Err(StoreFailure::Unavailable)),
        "a person actor was resolved on another organization's transaction: {resolved:?}"
    );
}
