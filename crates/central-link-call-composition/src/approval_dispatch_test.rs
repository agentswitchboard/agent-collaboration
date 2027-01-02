//! The holder step rechecks its link authority on the lent transaction (guard map G51).
//!
//! The typed dispatch checks the attachment before it borrows the organization's
//! transaction; the attachment can lapse before the step reads the applying time. This test
//! calls the step directly with a clock at the attachment's expiry.
use std::sync::Arc;

use super::*;
use crate::composition_test_store::{
    ATTACHMENT_EXPIRES_MS, CompositionStore, CountingIds, FixedClock, within_commit,
};

#[tokio::test]
async fn a_holder_call_whose_attachment_lapsed_applies_nothing() {
    // Arrange
    let store = CompositionStore::open().await;
    let machine = store.machine().await;
    let mut loan = store.loan().await;
    let run: RouterRunId = "019ac19f-aa00-7000-8000-00000000a103".parse().unwrap();

    // Act
    let lapsed = within_commit(|scope| {
        Box::pin(async move {
            apply_checked_holder(
                &mut loan,
                scope,
                (machine, run),
                Arc::new(FixedClock(ATTACHMENT_EXPIRES_MS)),
                Arc::new(CountingIds::default()),
                HolderCommand::Register,
                None,
            )
            .await
            .map(|applied| {
                matches!(
                    applied,
                    PendingHolderApply::AuthorityLapsed(MachineLinkCloseCode::Expired)
                )
            })
        })
    })
    .await;

    // Assert
    assert!(
        matches!(lapsed, Ok(true)),
        "a holder call whose attachment lapsed was applied: {lapsed:?}"
    );
}
