use super::{
    DirectHandoff, HandoverRunner, ManagedNoticePort, NoticeAuthority, RecipientSessionAnswer,
    RecipientSessionDirectory, SessionRef, SharedOutcomeDigest, SyncTime,
};
use crate::{
    custody_run_group::CustodyStop,
    fallback_nudge::{FallbackNudgePort, WaitingFallbackBatch, WaitingFallbackPayload},
    handover_notice::{ManagedNoticeRun, NoticeDeferred, NoticeFuture},
    recipient_inbox::RecipientInbox,
};
use router_clock::ClockNow as _;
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
async fn rex_receives_only_not_open_or_unreachable_ids_and_cannot_mark_seen() {
    let (_root, clock, target, record, store) = waiting_message().await;
    let inbox = Arc::new(tokio::sync::Mutex::new(RecipientInbox::new(
        store,
        target.machine_id.clone(),
        Arc::new(Local),
        clock.clone(),
    )));
    let stop = CustodyStop::new();
    for outcome in [
        NoticeDeferred::NotOpen,
        NoticeDeferred::NoWayIn,
        NoticeDeferred::WaitingForApproval,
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
        let expected =
            matches!(outcome, NoticeDeferred::NotOpen | NoticeDeferred::NoWayIn).then(|| {
                WaitingFallbackBatch {
                    target: target.clone(),
                    payload: WaitingFallbackPayload::Direct {
                        message_ids: vec![record.message_id.clone()],
                    },
                }
            });
        assert_eq!(rx.try_recv().ok(), expected);
        let rows = inbox.lock().await.direct_handoffs().await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows.first().unwrap().handoff, DirectHandoff::Waiting);
    }
}

async fn waiting_message() -> (
    tempfile::TempDir,
    Arc<ManualClock>,
    SessionRef,
    MessageRecord,
    InboxStore,
) {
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

    (root, clock, target, record, store)
}

#[tokio::test]
async fn the_handover_runner_reports_a_wait_once_until_the_reason_changes() {
    use crate::message_waits::{DetailResult, MessageWaitPort};
    use central_link_protocol::message_wait_rpc::ReportMessageWaits;
    use router_clock::ClockInstant;
    use workspace_model::message_wait::MessageWaitReason;

    #[derive(Default)]
    struct Reports(std::sync::Mutex<Vec<ReportMessageWaits>>);
    impl MessageWaitPort for Reports {
        fn detail<'a>(
            &'a self,
            _: &'a SessionRef,
            _: MessageId,
            _: ClockInstant,
        ) -> NoticeFuture<'a, DetailResult> {
            panic!("a recipient does not read the sender's status")
        }
        fn report(&self, batch: ReportMessageWaits, _: ClockInstant) -> NoticeFuture<'_, bool> {
            self.0.lock().unwrap().push(batch);
            Box::pin(std::future::ready(true))
        }
    }

    let (_root, clock, target, record, mut store) = waiting_message().await;
    store
        .mark_receipt_confirmed(&record.message_id, clock.now().unix_millis())
        .await
        .unwrap();
    let inbox = RecipientInbox::new(
        store,
        target.machine_id.clone(),
        Arc::new(Local),
        clock.clone(),
    );
    let stop = CustodyStop::new();
    let reports = Arc::new(Reports::default());
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let mut runner = HandoverRunner::new(
        Arc::new(Closed(NoticeDeferred::NoWayIn, tx.clone())),
        Arc::new(tokio::sync::Mutex::new(inbox)),
        clock.clone(),
        Arc::new(NoticeAuthority::new()),
        stop.0.subscribe(),
        SharedOutcomeDigest::default(),
    )
    .with_message_waits(Some(reports.clone()));

    for (reason, count) in [
        (NoticeDeferred::NoWayIn, 1),
        (NoticeDeferred::NoWayIn, 1),
        (NoticeDeferred::WaitingForApproval, 2),
    ] {
        runner.port = Arc::new(Closed(reason, tx.clone()));
        clock.advance(std::time::Duration::from_secs(60)).unwrap();
        runner
            .visit_mark(
                SyncTime::from_unix_millis(clock.now().unix_millis() + 60_000),
                &mut |e| panic!("{e:?}"),
            )
            .await;
        assert_eq!(rx.try_recv().is_ok(), reason == NoticeDeferred::NoWayIn);
        assert_eq!(reports.0.lock().unwrap().len(), count);
    }
    let batches = reports.0.lock().unwrap();
    for (batch, reason) in batches.iter().zip([
        MessageWaitReason::NoWayIn,
        MessageWaitReason::WaitingForApproval,
    ]) {
        assert_eq!(batch.reports().len(), 1);
        assert_eq!(batch.reports()[0].message_id, record.message_id);
        assert_eq!(batch.reports()[0].reason, reason);
    }
}

#[tokio::test]
async fn closed_waiting_notices_leave_the_minute_loop_even_after_an_interrupted_close() {
    use crate::recipient_sessions::SessionId;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use switchboard_machine_core_store::NotSeenReason;

    #[derive(Default)]
    struct ClosedRecipient(AtomicUsize);
    impl RecipientSessionDirectory for ClosedRecipient {
        fn query_recipient_session<'a>(
            &'a self,
            _: &'a SessionId,
        ) -> NoticeFuture<'a, RecipientSessionAnswer> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(std::future::ready(RecipientSessionAnswer::SessionClosed))
        }
    }
    let (_root, clock, target, record, store) = waiting_message().await;
    let directory = Arc::new(ClosedRecipient::default());
    let inbox = Arc::new(tokio::sync::Mutex::new(RecipientInbox::new(
        store,
        target.machine_id.clone(),
        directory.clone(),
        clock.clone(),
    )));
    let stop = CustodyStop::new();
    let (tx, mut nudges) = tokio::sync::mpsc::channel(1);
    let mut runner = HandoverRunner::new(
        Arc::new(Closed(NoticeDeferred::NotOpen, tx)),
        inbox.clone(),
        clock.clone(),
        Arc::new(NoticeAuthority::new()),
        stop.0.subscribe(),
        SharedOutcomeDigest::default(),
    );
    for _ in 0..3 {
        clock.advance(std::time::Duration::from_secs(60)).unwrap();
        runner
            .visit_mark(
                SyncTime::from_unix_millis(clock.now().unix_millis() + 60_000),
                &mut |error| panic!("{error:?}"),
            )
            .await;
        let mut locked = inbox.lock().await;
        assert!(locked.waiting_notice_handoffs().await.unwrap().is_empty());
        let rows = locked.direct_handoffs().await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].message_id, record.message_id);
        assert_eq!(
            rows[0].handoff,
            DirectHandoff::NotSeen {
                reason: Some(NotSeenReason::SessionClosed)
            }
        );
    }
    assert_eq!(directory.0.load(Ordering::SeqCst), 1);
    assert!(nudges.try_recv().is_err());
}
