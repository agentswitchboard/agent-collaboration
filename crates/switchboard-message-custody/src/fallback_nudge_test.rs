use super::{
    DirectHandoff, HandoverRunner, ManagedNoticePort, NoticeAuthority, RecipientSessionAnswer,
    RecipientSessionDirectory, RuntimeClock, SessionRef, SharedOutcomeDigest, SyncTime,
};
use crate::{
    custody_run_group::CustodyStop,
    fallback_nudge::{FallbackNudgePort, WaitingFallbackBatch, WaitingFallbackPayload},
    handover_notice::{ManagedNoticeRun, NoticeDeferred, NoticeFuture},
    recipient_inbox::RecipientInbox,
};
use router_clock::ManualClock;
use runtime_primitives::Clock;
use std::sync::Arc;
use switchboard_machine_core_store::{
    InboxDecision, InboxOfferExpiry, InboxStore, MachineLocalStore,
};
use workspace_ids::{ApprovalRequestId, MessageId};
use workspace_model::central_mail::{MessageBody, MessageDelivery, MessageRecord};

struct Local;
impl RecipientSessionDirectory for Local {
    fn query_recipient_session<'a>(
        &'a self,
        _: &'a workspace_ids::SessionId,
    ) -> NoticeFuture<'a, RecipientSessionAnswer> {
        Box::pin(std::future::ready(RecipientSessionAnswer::KnownOnce))
    }
}
struct Closed(
    NoticeDeferred,
    tokio::sync::mpsc::Sender<WaitingFallbackBatch>,
);
impl ManagedNoticePort for Closed {
    fn fallback_nudge(&self) -> Option<&dyn FallbackNudgePort> {
        Some(self)
    }
    fn ready<'a>(
        &'a self,
        _: &'a SessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        Box::pin(std::future::ready(Err(self.0)))
    }
}
impl FallbackNudgePort for Closed {
    fn enqueue_waiting(&self, batch: WaitingFallbackBatch) {
        self.1.try_send(batch).unwrap();
    }
    fn notify_inbox_read(&self, _: &SessionRef, _: &[MessageId]) {}
    fn notify_approvals_observed(&self, _: &SessionRef, _: &[ApprovalRequestId]) {}
}
#[tokio::test]
async fn rex_only_receives_not_open_direct_ids_and_cannot_mark_seen() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
    let target = SessionRef {
        machine_id: "019f0000-0000-7000-8000-000000000011".parse().unwrap(),
        session_id: "local".parse().unwrap(),
    };
    let mut store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("test.sqlite"))
            .await
            .unwrap(),
    );
    let record = MessageRecord::queued_central(
        "019f0000-0000-7000-8000-000000000012".parse().unwrap(),
        target.clone(),
        MessageBody::Direct {
            body: "private".to_owned().try_into().unwrap(),
            delivery: MessageDelivery::Auto,
            reply_to: None,
        },
        clock.utc_now(),
    );
    store
        .record_delivery(
            &record,
            InboxDecision::Accepted,
            clock.now().unix_millis(),
            InboxOfferExpiry::DirectWithExpiry(
                clock.utc_now() + std::time::Duration::from_secs(600),
            ),
        )
        .await
        .unwrap();
    let inbox = Arc::new(tokio::sync::Mutex::new(RecipientInbox::new(
        store,
        target.machine_id.clone(),
        Arc::new(Local),
        clock.clone(),
    )));
    let stop = CustodyStop::new();
    for outcome in [
        NoticeDeferred::NotOpen,
        NoticeDeferred::WaitingForSession,
        NoticeDeferred::UnprovedRecipient,
        NoticeDeferred::RunChanged,
    ] {
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let mut runner = HandoverRunner::new(
            Arc::new(Closed(outcome, tx)),
            inbox.clone(),
            clock.clone(),
            Arc::new(NoticeAuthority::new()),
            stop.0.subscribe(),
            SharedOutcomeDigest::default(),
        );
        runner
            .visit_mark(
                SyncTime::from_unix_millis(clock.now().unix_millis() + 2000),
                &mut |e| panic!("{e:?}"),
            )
            .await;
        let expected = (outcome == NoticeDeferred::NotOpen).then(|| WaitingFallbackBatch {
            target: target.clone(),
            payload: WaitingFallbackPayload::Direct {
                message_ids: vec![record.message_id.clone()],
            },
        });
        assert_eq!(rx.try_recv().ok(), expected);
        let rows = inbox.lock().await.direct_handoffs().await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows.first().unwrap().handoff, DirectHandoff::Waiting);
    }
}
