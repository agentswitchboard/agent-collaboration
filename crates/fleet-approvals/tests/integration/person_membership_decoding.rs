//! The person approval scope decodes every validated membership value before
//! it grants anything (`human-workspace-membership` M3, `data-and-access-spec`
//! DA-R11): a damaged row that the role and state alone would accept fails
//! the person's real list call as corrupt instead of authorizing it.
use approval_request_protocol::{ApprovalListFilter, ApprovalListReply, RaiseReply};
use central_storage::{CorruptReason, StoreFailure};
use fleet_approvals::{ApprovalApplyFailure, PersonApprovalStoreReply};
use fleet_signin::approval_person_commands::{ApprovalListRequest, ApprovalPersonOperation};

use super::{
    approval_atomicity_person::{apply_person, person_attachment},
    approval_store_cases::{fixture_with_owner, raise_and_commit},
    fixtures::{key, provider},
};

/// Each damage keeps the deciding person's row active with an approving
/// role, so only the full decoder can refuse it.
const DAMAGES: [(&str, &str); 4] = [
    (
        "UPDATE workspace_members SET membership_generation=0 WHERE person_id='019ac19f-aa00-7000-8000-00000000000b'",
        "workspace_members.membership_generation",
    ),
    (
        "UPDATE workspace_members SET removed_at='1970-01-01T00:00:00.000Z',removed_by_person_id='019ac19f-aa00-7000-8000-00000000000b' WHERE person_id='019ac19f-aa00-7000-8000-00000000000b'",
        "workspace_members.removal_pair",
    ),
    (
        "UPDATE workspace_members SET removed_at='1970-01-01T00:00:00.000Z' WHERE person_id='019ac19f-aa00-7000-8000-00000000000b'",
        "workspace_members.removal_pair",
    ),
    (
        "UPDATE workspace_members SET added_via='migrated' WHERE person_id='019ac19f-aa00-7000-8000-00000000000b'",
        "workspace_members.added_via",
    ),
];

#[tokio::test]
async fn a_damaged_membership_fails_the_person_scope_instead_of_authorizing() {
    for (damage, column) in DAMAGES {
        // Arrange: one waiting request the person may see while the row is sound.
        let (fixture, holder, requester) = fixture_with_owner().await;
        let raise = provider(&key(&holder.run, 1), &requester, "Scoped request");
        assert!(matches!(
            raise_and_commit(&fixture, &holder, &raise).await.0,
            RaiseReply::Receipt { .. }
        ));
        let attachment = person_attachment(&fixture, &holder).await;
        let command = ApprovalPersonOperation::List(ApprovalListRequest {
            limit: Default::default(),
            organization: holder.organization_id.clone(),
            filter: ApprovalListFilter::All,
            cursor: None,
            session_id: None,
        });
        let (sound, _) = apply_person(&fixture, None, &attachment, &command).await;
        let (proof, output) = sound.unwrap();
        let PersonApprovalStoreReply::List(reply) = output.reply else {
            panic!("expected a People list");
        };
        assert!(
            matches!(reply.take_fixture_reply(&proof).unwrap(), ApprovalListReply::Page { items, .. } if items.len() == 1),
            "the sound membership must reach the request"
        );

        // Act: damage a value the role/state projection never read.
        fixture.alter_fixture(damage).await;
        let (damaged, _) = apply_person(&fixture, None, &attachment, &command).await;

        // Assert
        assert!(
            matches!(
                &damaged,
                Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
                    reason: CorruptReason::BadValue { column: found },
                })) if found == column
            ),
            "{column}: {:?}",
            damaged.map(|_| ())
        );
    }
}
