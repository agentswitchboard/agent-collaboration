//! Store counterexamples on a lent transaction that reports one fact differently
//! (guard map G31, G34, G55, G73, G96).
//!
//! A person is admitted on the loan's organization, and the store checks that organization
//! again before it reads or writes. These tests admit a person on the fixture's real loan,
//! then have the loan report another organization on the one lookup the store's guard
//! makes, return one more row than its SQL limit, or report two rows for a one-row write.
use std::num::NonZeroU16;

use approval_request_protocol::ApprovalListFilter;
use central_storage::{CorruptReason, StoreFailure};
use fleet_approvals::{
    ActorApprovalSessionFacts, ApprovalApplyFailure, ApprovalApplyingStore, ApprovalApplyingTime,
    ApprovalCommitProof, PersonApprovalStoreOutput, PersonApprovalStoreReply, apply_person_command,
};
use fleet_runtime_ports::Clock;
use fleet_signin::{
    admit_person_link_approval,
    approval_person_commands::{
        ApprovalDecideReply, ApprovalDecideRequest, ApprovalListReply, ApprovalListRequest,
        ApprovalPersonOperation,
    },
    person_proof::PersonSocketAttachment,
};

use super::{
    approval_atomicity_person::{
        apply_person, decision_reply, person_attachment, retained_only_attachment,
    },
    approval_atomicity_raise_stop::waiting_approval,
    approval_store_cases::{fixture_with_owner, raise_and_commit},
    fixtures::{answer, key, operation_id, person_id, provider},
    foreign_organization::{ForeignOrganization, other_organization},
    native_approval_store::NativeApprovalStoreFixture,
    tampered_loan::TamperedLoan,
};

const PEOPLE_PAGE: &str = include_str!("../../src/queries/read_person_approval_page.sql");
/// Admission looks the organization up first and the applying time second; the store's
/// own check is the next lookup.
const STORE_ORGANIZATION_LOOKUP: usize = 2;

fn corrupt_column<T>(result: &Result<T, ApprovalApplyFailure>, column: &str) -> bool {
    matches!(
        result,
        Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
            reason: CorruptReason::BadValue { column: found },
        })) if found == column
    )
}

/// Admits `command` on the fixture's loan, then applies it while the loan reports another
/// organization to the store's organization check.
async fn apply_on_shifted_organization(
    fixture: &NativeApprovalStoreFixture,
    attachment: &PersonSocketAttachment,
    command: &ApprovalPersonOperation,
) -> Result<(ApprovalCommitProof, Option<PersonApprovalStoreOutput>), ApprovalApplyFailure> {
    fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut tampered = TamperedLoan::new(loan)
                .reporting_organization(STORE_ORGANIZATION_LOOKUP, other_organization());
            let admitted = admit_person_link_approval(attachment, command.clone(), &mut tampered)
                .await?
                .expect("the person must be admitted on the applying loan");
            apply_person_command(admitted, &commit, ids).await
        })
        .await
        .0
}

fn decide(
    holder_organization: &fleet_identity_protocol::OrganizationId,
    request: &approval_request_protocol::ApprovalRequestId,
) -> ApprovalPersonOperation {
    ApprovalPersonOperation::Decide(ApprovalDecideRequest {
        organization: holder_organization.clone(),
        request_id: request.clone(),
        operation_id: operation_id(101),
        answer: answer(1),
    })
}

#[tokio::test]
async fn a_person_decision_on_another_organizations_transaction_is_corrupt() {
    // Arrange
    let (fixture, holder, _, raise, _) = waiting_approval("Decided elsewhere").await;
    let attachment = person_attachment(&fixture, &holder).await;

    // Act
    let decided = apply_on_shifted_organization(
        &fixture,
        &attachment,
        &decide(&holder.organization_id, raise.request_id()),
    )
    .await
    .map(|_| ());

    // Assert
    assert!(
        corrupt_column(&decided, "approval_store.person_organization"),
        "a person decision was applied on another organization's transaction: {decided:?}"
    );
}

#[tokio::test]
async fn a_decision_retry_on_another_organizations_transaction_recovers_nothing() {
    // Arrange: the person decided; a retry without permission to decide follows.
    let (fixture, holder, _, raise, _) = waiting_approval("Retried elsewhere").await;
    let attachment = person_attachment(&fixture, &holder).await;
    let command = decide(&holder.organization_id, raise.request_id());
    let (decided, _) = apply_person(&fixture, None, &attachment, &command).await;
    assert!(matches!(
        decision_reply(decided.unwrap()).0,
        ApprovalDecideReply::SavedDecision { .. }
    ));
    let retry = retained_only_attachment(&fixture, &holder);

    // Act
    let replayed = apply_on_shifted_organization(&fixture, &retry, &command)
        .await
        .map(|(_, output)| output.is_some());

    // Assert
    assert!(
        matches!(replayed, Ok(false)),
        "a decision retry on another organization's transaction recovered a decision: {replayed:?}"
    );
}

#[tokio::test]
async fn a_people_list_on_another_organizations_transaction_is_empty() {
    // Arrange
    let (fixture, holder, _, _, _) = waiting_approval("Listed elsewhere").await;
    let attachment = person_attachment(&fixture, &holder).await;
    let command = ApprovalPersonOperation::List(ApprovalListRequest {
        limit: Default::default(),
        organization: holder.organization_id.clone(),
        filter: ApprovalListFilter::All,
        cursor: None,
        session_id: None,
    });

    // Act
    let listed = apply_on_shifted_organization(&fixture, &attachment, &command).await;

    // Assert
    let empty = match listed {
        Ok((proof, Some(PersonApprovalStoreOutput {
            reply: PersonApprovalStoreReply::List(reply),
            ..
        }))) => reply.take_fixture_reply(&proof).is_ok_and(|page| {
            matches!(page, ApprovalListReply::Page { items, next: None } if items.is_empty())
        }),
        _ => false,
    };
    assert!(
        empty,
        "a People list was built on another organization's transaction"
    );
}

#[tokio::test]
async fn a_people_page_for_another_organization_than_the_transaction_is_empty() {
    // Arrange: the fixture organization holds a People request; the loan is another's.
    let (fixture, holder, requester) = fixture_with_owner().await;
    let request = provider(&key(&holder.run, 1), &requester, "Paged elsewhere");
    assert!(matches!(
        raise_and_commit(&fixture, &holder, &request).await.0,
        approval_request_protocol::RaiseReply::Receipt { .. }
    ));

    // Act
    let (listed, _) = fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut foreign = ForeignOrganization {
                loan,
                organization: other_organization(),
            };
            let mut store = ApprovalApplyingStore::new(
                &commit,
                &mut foreign,
                &ActorApprovalSessionFacts,
                &fixture.clock,
                ids,
            );
            let page = store
                .fixture_list_person_approvals(
                    &holder.organization_id,
                    &person_id(11),
                    None,
                    NonZeroU16::new(10).unwrap(),
                )
                .await?;
            drop(store.finish_effects());
            Ok(page)
        })
        .await;

    // Assert
    let empty = listed.is_ok_and(|(proof, page)| {
        page.take_fixture_reply(&proof)
            .is_ok_and(|page| page.requests.is_empty())
    });
    assert!(
        empty,
        "a People page was listed for another organization than the transaction's"
    );
}

#[tokio::test]
async fn a_people_page_with_more_rows_than_its_limit_is_corrupt() {
    // Arrange: two People requests fill a one-request page and its lookahead row; the
    // visible read returns one row more.
    let (fixture, holder, requester) = fixture_with_owner().await;
    for number in 1..=2 {
        let request = provider(&key(&holder.run, number), &requester, "Overfull page");
        assert!(matches!(
            raise_and_commit(&fixture, &holder, &request).await.0,
            approval_request_protocol::RaiseReply::Receipt { .. }
        ));
    }

    // Act
    let (listed, _) = fixture
        .apply_on_loan(None, async |loan, commit, ids| {
            let mut tampered = TamperedLoan::new(loan).repeating_last_row(PEOPLE_PAGE, 1);
            let mut store = ApprovalApplyingStore::new(
                &commit,
                &mut tampered,
                &ActorApprovalSessionFacts,
                &fixture.clock,
                ids,
            );
            let page = store
                .fixture_list_person_approvals(
                    &holder.organization_id,
                    &person_id(11),
                    None,
                    NonZeroU16::new(1).unwrap(),
                )
                .await;
            drop(store.finish_effects());
            Ok(page.map(|_| ()))
        })
        .await;

    // Assert
    let listed = listed.and_then(|(_, page)| page);
    assert!(
        corrupt_column(&listed, "approval_requests.selection_limit"),
        "a People page with more rows than its limit was built: {listed:?}"
    );
}

#[tokio::test]
async fn an_approval_time_advance_reporting_two_rows_is_corrupt() {
    // Arrange
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    fixture.provision_organization().await;
    fixture.clock.set_millis(100);

    // Act
    let (advanced, _) = fixture
        .apply_on_loan(None, async |loan, _, _| {
            let mut tampered = TamperedLoan::new(loan).adding_changed_rows(1);
            let time = ApprovalApplyingTime::read(&mut tampered, fixture.clock.now()).await?;
            Ok(time.persist(&mut tampered).await)
        })
        .await;

    // Assert
    let persisted = advanced
        .map_err(|failure| format!("{failure:?}"))
        .map(|(_, persisted)| persisted);
    assert!(
        matches!(
            &persisted,
            Ok(Err(StoreFailure::Corrupt {
                reason: CorruptReason::BadValue { column },
            })) if column == "approval_applying_time.organization_id"
        ),
        "an approval time advance that reported two rows was accepted: {persisted:?}"
    );
}
