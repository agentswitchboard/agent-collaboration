//! The parent session step rechecks its link authority on the lent transaction
//! (guard map G95).
//!
//! The typed dispatch checks the attachment before it borrows the organization's
//! transaction; the attachment can lapse before the step authenticates the session. This
//! test calls the step directly with a clock at the attachment's expiry.
use std::sync::Arc;

use approval_request_protocol::ListApprovalsForSessionRequest;
use central_link_protocol::approval_rpc::ApprovalServiceTarget;

use super::*;
use crate::composition_test_store::{
    ATTACHMENT_EXPIRES_MS, CompositionStore, CountingIds, FixedClock, organization, within_commit,
};

#[tokio::test]
async fn a_parent_call_whose_attachment_lapsed_is_refused_as_lapsed() {
    // Arrange
    let store = CompositionStore::open().await;
    let machine = store.machine().await;
    let mut loan = store.loan().await;
    let call = ParentApprovalCall {
        target: ApprovalServiceTarget {
            organization_id: organization(),
        },
        session: "019ac19f-aa00-7000-8000-00000000a1a0".parse().unwrap(),
        secret: SessionSecret::from_bytes(&[7; 32]),
        operation: ParentApprovalOperation::List(ListApprovalsForSessionRequest { cursor: None }),
    };

    // Act
    let lapsed = within_commit(|scope| {
        Box::pin(async move {
            apply_parent(
                &mut loan,
                scope,
                machine,
                call,
                Arc::new(FixedClock(ATTACHMENT_EXPIRES_MS)),
                Arc::new(CountingIds::default()),
            )
            .await
            .map(|applied| {
                matches!(
                    applied,
                    ParentPendingApply::Refused(LinkCallRefusal::AuthorityLapsed { .. })
                )
            })
        })
    })
    .await;

    // Assert
    assert!(
        matches!(lapsed, Ok(true)),
        "a parent call whose attachment lapsed was applied: {lapsed:?}"
    );
}
