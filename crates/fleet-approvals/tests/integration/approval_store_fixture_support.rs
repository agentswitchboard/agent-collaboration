use approval_request_protocol::{Raise, RaiseReply, RegisterRunReply};
use central_storage::StoreFailure;
use fleet_approvals::{
    ApprovalApplyFailure, ApprovalDecideInput, ApprovalHolderCommand, ApprovalHolderReply,
    ApprovalHolderScope, ApprovalRun, ApprovalSession,
};
use fleet_identity_protocol::OrganizationId;
use workspace_ids::ApprovalRequestId;

use super::super::{
    fixtures::{answer, enrollment, operation_id, person_id, router_run, session},
    native_approval_store::{ApprovalTransactionEvidence, NativeApprovalStoreFixture},
};

pub(in super::super) fn first_holder() -> ApprovalHolderScope {
    ApprovalHolderScope {
        organization_id: OrganizationId::try_from(
            "019ac19f-aa00-7000-8000-00000000a100".to_owned(),
        )
        .unwrap(),
        run: ApprovalRun {
            enrollment: enrollment(0xa101, 0xa102),
            router_run: router_run(0xa103),
        },
    }
}

pub(in super::super) async fn register(
    fixture: &NativeApprovalStoreFixture,
    holder: &ApprovalHolderScope,
) {
    fixture.store_enrollment(holder, "live").await;
    let (outcome, evidence) = fixture
        .apply(None, async |store| {
            store
                .register_approval_run(
                    &fleet_approvals::ApprovalHolderAdmission::for_fixture_scope(holder),
                )
                .await
        })
        .await;
    assert_eq!(outcome.unwrap().reply, RegisterRunReply::Registered {});
    assert_eq!(evidence.sql_writes.len(), 1);
}

pub(in super::super) async fn fixture_with_owner() -> (
    NativeApprovalStoreFixture,
    ApprovalHolderScope,
    ApprovalSession,
) {
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    let holder = first_holder();
    let requester = session(&holder.run.enrollment, 0xa104);
    register(&fixture, &holder).await;
    fixture
        .store_session(&holder.organization_id, &requester, None, true)
        .await;
    (fixture, holder, requester)
}

pub(in super::super) fn decide_input(
    request_id: &ApprovalRequestId,
    operation: u16,
    choice: u8,
) -> ApprovalDecideInput {
    ApprovalDecideInput {
        request_id: request_id.clone(),
        operation_id: operation_id(operation),
        value: answer(choice),
    }
}

pub(in super::super) async fn raise_and_commit(
    fixture: &NativeApprovalStoreFixture,
    holder: &ApprovalHolderScope,
    raise: &Raise,
) -> (RaiseReply, ApprovalTransactionEvidence) {
    let (outcome, evidence) = fixture
        .apply(None, async |store| {
            store
                .apply_holder_command(
                    &fleet_approvals::ApprovalHolderAdmission::for_fixture_scope(holder),
                    ApprovalHolderCommand::Raise(Box::new(raise.clone())),
                )
                .await
        })
        .await;
    let ApprovalHolderReply::Raised(reply) = outcome.unwrap().reply else {
        panic!("the holder command must return a Raise reply");
    };
    (reply, evidence)
}

pub(super) async fn assert_corrupt_read(
    fixture: &NativeApprovalStoreFixture,
    holder: &ApprovalHolderScope,
    request_id: &ApprovalRequestId,
    column: Option<&str>,
) {
    let (read, evidence) = fixture
        .apply(None, async |store| {
            store
                .fixture_read_person_approval(&holder.organization_id, &person_id(11), request_id)
                .await
        })
        .await;
    if let Some(expected) = column {
        assert!(
            matches!(&read, Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
                reason: central_storage::CorruptReason::BadValue { column },
            })) if column == expected),
            "expected corruption at {expected}, got {read:?}"
        );
    } else {
        assert!(
            matches!(
                &read,
                Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt { .. }))
            ),
            "{read:?}"
        );
    }
    assert!(evidence.sql_writes.is_empty());
}

pub(in super::super) async fn snapshot(fixture: &NativeApprovalStoreFixture) -> Vec<String> {
    let mut rows = fixture
        .inspect_rows(include_str!("../fixtures/approval_store_snapshot.sql"))
        .await;
    // Keep native-only evidence after the shared Workerd snapshot.
    rows.extend(
        fixture
            .inspect_rows(include_str!(
                "../fixtures/native_approval_store_snapshot.sql"
            ))
            .await,
    );
    rows
}
