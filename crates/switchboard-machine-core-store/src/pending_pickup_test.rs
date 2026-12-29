use super::super::tests::{fixture_expiry, message};
use super::{
    DirectHandoff, DirectHandoffChange, HandoffCommit, InboxDecision, InboxStore, NoticeAttemptId,
};
use crate::MachineLocalStore;
use workspace_model::Timestamp;

#[tokio::test]
async fn restart_finds_pending_pickup_without_offering_it_again() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let mut store = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let delivery = message(1);
    store
        .record_delivery(
            &delivery,
            InboxDecision::Accepted,
            1000,
            fixture_expiry(1000),
        )
        .await
        .unwrap();
    let now = Timestamp::from_timestamp_millis(1001).unwrap();
    let attempt = NoticeAttemptId::mint(now);
    let writing = DirectHandoff::Writing { attempt };
    let pending = DirectHandoff::PendingPickup { attempt };
    for (expected, next) in [(DirectHandoff::Waiting, writing), (writing, pending)] {
        assert_eq!(
            store
                .compare_and_set_direct_handoffs(
                    &delivery.target,
                    &[DirectHandoffChange {
                        message_id: delivery.message_id.clone(),
                        expected,
                        next
                    }],
                    now
                )
                .await
                .unwrap(),
            HandoffCommit::Committed
        );
    }
    drop(store);
    let mut reopened = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let recovery = reopened
        .scan_writing_direct_handoffs()
        .await
        .unwrap()
        .expect_clean();
    assert!(matches!(recovery.as_slice(),[row] if row.handoff==pending));
    assert!(
        reopened
            .scan_waiting_notice_handoffs()
            .await
            .unwrap()
            .expect_clean()
            .is_empty()
    );
    assert!(!reopened.has_handoff_receipt_owed().await.unwrap());
}
