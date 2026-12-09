use central_link_client::{
    AdmittedConnection, CorrelatedReceiptResults, CorrelatedRequestReply, CorrelatedStatusReply,
    ImmediateRequestCommand, LinkLaneDisposition, LinkLaneEvent, ReadyLinkLane,
    RegisteredConnection, RequestStatusCommand, SubmitReceiptsCommand, WriteBatchCommand,
    WriteBatchDisposition,
};
use central_link_protocol::{RequestScope, RequestStatusQuery};
use router_clock::ClockInstant;
use std::{
    future::{Future, pending, poll_fn},
    pin::Pin,
    sync::Arc,
    task::Poll,
    time::Duration,
};
use switchboard_machine_core_store::{
    InboxStore, MachineLocalStore, OutboxQueuedWrite, OutboxRequestStatus, OutboxStorage,
};
use switchboard_message_custody::{
    custody_link::CustodyLink,
    custody_status::CustodyRequestStatus,
    custody_submission::{Submission, SubmissionPayload},
    custody_task::{CustodyEventSink, CustodyTaskEvent, custody_task},
    outbox_work::OutboxWork,
    recipient_inbox::RecipientInbox,
};
use tokio::sync::{Notify, mpsc, oneshot, watch};
use workspace_ids::{MachineId, MessageId};
use workspace_model::central_mail::MessageStatus;

use super::{
    batch_replay::{KnownRecipient, NoFlushJitter, ScriptedBatchLane, new_admission},
    faulted_overlay::FaultCampaign,
    outbox_timing::{manual_clock, open_outbox, thread_post},
};

struct HoldBatchLane {
    peer: Arc<ScriptedBatchLane>,
    submitted: Notify,
    release: Notify,
}

impl ReadyLinkLane for HoldBatchLane {
    fn watch_admitted(&self) -> watch::Receiver<Option<AdmittedConnection>> {
        self.peer.watch_admitted()
    }
    fn watch_registered(&self) -> watch::Receiver<Option<RegisteredConnection>> {
        self.peer.watch_registered()
    }

    fn submit_write_batch(
        &self,
        command: WriteBatchCommand,
    ) -> Pin<Box<dyn Future<Output = WriteBatchDisposition> + Send + '_>> {
        Box::pin(async move {
            self.submitted.notify_one();
            self.release.notified().await;
            self.peer.submit_write_batch(command).await
        })
    }

    fn submit_receipts(
        &self,
        command: SubmitReceiptsCommand,
    ) -> Pin<Box<dyn Future<Output = LinkLaneDisposition<CorrelatedReceiptResults>> + Send + '_>>
    {
        self.peer.submit_receipts(command)
    }
    fn request_status(
        &self,
        command: RequestStatusCommand,
    ) -> Pin<Box<dyn Future<Output = LinkLaneDisposition<CorrelatedStatusReply>> + Send + '_>> {
        self.peer.request_status(command)
    }
    fn submit_immediate_request(
        &self,
        command: ImmediateRequestCommand,
    ) -> Pin<Box<dyn Future<Output = LinkLaneDisposition<CorrelatedRequestReply>> + Send + '_>>
    {
        self.peer.submit_immediate_request(command)
    }
    fn next_event(&self) -> Pin<Box<dyn Future<Output = Option<LinkLaneEvent>> + Send + '_>> {
        self.peer.next_event()
    }
}

/// A test worker records custody events for assertions on its flush report.
pub(super) struct ObserveTask(pub(super) mpsc::UnboundedSender<CustodyTaskEvent>);

impl CustodyEventSink for ObserveTask {
    fn record_event(&self, event: CustodyTaskEvent) {
        let _ = self.0.send(event);
    }
}

#[tokio::test]
async fn an_awaiting_batch_does_not_hold_an_immediate_status_read() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let clock = manual_clock(1_763_380_780_000);
    let machine: MachineId = "019f0000-0000-7000-8000-000000000011".parse().unwrap();
    let peer = Arc::new(ScriptedBatchLane::new(
        new_admission(machine.clone(), clock.clone()),
        clock.clone(),
        Default::default(),
    ));
    let lane = Arc::new(HoldBatchLane {
        peer: peer.clone(),
        submitted: Notify::new(),
        release: Notify::new(),
    });
    let outbox = OutboxWork::new(Box::new(open_outbox(&path).await), clock.clone())
        .with_session_proof(crate::fixture_session_proof::fixture_session_proof());
    let inbox = RecipientInbox::new(
        InboxStore::new(MachineLocalStore::open(&path).await.unwrap()),
        machine,
        Arc::new(KnownRecipient),
        clock.clone(),
    );
    let custody = CustodyLink::new(
        lane.clone(),
        clock.clone(),
        Arc::new(NoFlushJitter),
        outbox,
        inbox,
    );
    let (sender, mut events) = mpsc::unbounded_channel();
    let (calls, group) = custody_task(custody, Arc::new(ObserveTask(sender)));
    let item = thread_post(98);
    let OutboxQueuedWrite::Workspace(request) = item.payload else {
        panic!("thread post fixture required");
    };
    assert!(matches!(
        calls
            .submit(item.caller.clone(), SubmissionPayload::Workspace(request))
            .await,
        Submission::InOutbox(_)
    ));
    clock
        .not_due_check_now(ClockInstant::ZERO.after(Duration::from_secs(20)))
        .await;
    clock.advance(Duration::from_secs(20)).unwrap();
    lane.submitted.notified().await;

    let message_id: MessageId = "019f0000-0000-7000-8000-000000000099".parse().unwrap();
    assert_eq!(
        calls.message_status(item.caller, message_id).await,
        Ok(Some(MessageStatus::NotFound {})),
        "an open batch cannot withhold the immediate read"
    );
    assert_eq!(peer.take_calls().len(), 1);
    assert!(
        peer.batch_commands().is_empty(),
        "the scripted batch still waits on the test barrier"
    );

    lane.release.notify_one();
    let observed = events.recv().await.unwrap();
    assert!(matches!(observed, CustodyTaskEvent::Flush(report)
        if matches!(report.answered.as_slice(), [answer] if answer.request == item.request)));
    group.request_stop();
    group.join().await.unwrap();
}

/// Holds every immediate request and status read open forever and reports when
/// custody drops it, which is the only way a lane command can be withdrawn.
struct HoldRemoteLane {
    peer: Arc<ScriptedBatchLane>,
    submitted: Notify,
    withdrawn: std::sync::Mutex<Option<oneshot::Sender<()>>>,
}

struct WithdrawalSignal(Option<oneshot::Sender<()>>);

impl Drop for WithdrawalSignal {
    fn drop(&mut self) {
        if let Some(signal) = self.0.take() {
            let _ = signal.send(());
        }
    }
}

impl HoldRemoteLane {
    fn hold<Answer>(&self) -> Pin<Box<dyn Future<Output = Answer> + Send + '_>> {
        let signal = WithdrawalSignal(
            self.withdrawn
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take(),
        );
        Box::pin(async move {
            let _signal = signal;
            self.submitted.notify_one();
            pending().await
        })
    }
}

impl ReadyLinkLane for HoldRemoteLane {
    fn watch_admitted(&self) -> watch::Receiver<Option<AdmittedConnection>> {
        self.peer.watch_admitted()
    }
    fn watch_registered(&self) -> watch::Receiver<Option<RegisteredConnection>> {
        self.peer.watch_registered()
    }
    fn submit_write_batch(
        &self,
        command: WriteBatchCommand,
    ) -> Pin<Box<dyn Future<Output = WriteBatchDisposition> + Send + '_>> {
        self.peer.submit_write_batch(command)
    }
    fn submit_receipts(
        &self,
        command: SubmitReceiptsCommand,
    ) -> Pin<Box<dyn Future<Output = LinkLaneDisposition<CorrelatedReceiptResults>> + Send + '_>>
    {
        self.peer.submit_receipts(command)
    }
    fn request_status(
        &self,
        _command: RequestStatusCommand,
    ) -> Pin<Box<dyn Future<Output = LinkLaneDisposition<CorrelatedStatusReply>> + Send + '_>> {
        self.hold()
    }
    fn submit_immediate_request(
        &self,
        _command: ImmediateRequestCommand,
    ) -> Pin<Box<dyn Future<Output = LinkLaneDisposition<CorrelatedRequestReply>> + Send + '_>>
    {
        self.hold()
    }
    fn next_event(&self) -> Pin<Box<dyn Future<Output = Option<LinkLaneEvent>> + Send + '_>> {
        self.peer.next_event()
    }
}

enum AbandonedRead {
    MessageStatus,
    RequestStatus,
}

/// A caller that stops waiting for a remote read must withdraw the lane command
/// that custody started for it; nothing else would ever free that lane slot.
#[expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "The shared scenario body of two tests must fail its calling test loudly."
)]
async fn abandoned_remote_read_withdraws_its_lane_command(read: AbandonedRead) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let clock = manual_clock(1_763_380_780_000);
    let machine: MachineId = "019f0000-0000-7000-8000-000000000011".parse().unwrap();
    let (withdrawn, mut withdrawal) = oneshot::channel();
    let lane = Arc::new(HoldRemoteLane {
        peer: Arc::new(ScriptedBatchLane::new(
            new_admission(machine.clone(), clock.clone()),
            clock.clone(),
            Default::default(),
        )),
        submitted: Notify::new(),
        withdrawn: std::sync::Mutex::new(Some(withdrawn)),
    });
    let outbox = OutboxWork::new(Box::new(open_outbox(&path).await), clock.clone())
        .with_session_proof(crate::fixture_session_proof::fixture_session_proof());
    let inbox = RecipientInbox::new(
        InboxStore::new(MachineLocalStore::open(&path).await.unwrap()),
        machine,
        Arc::new(KnownRecipient),
        clock.clone(),
    );
    let custody = CustodyLink::new(lane.clone(), clock, Arc::new(NoFlushJitter), outbox, inbox);
    let (sender, _events) = mpsc::unbounded_channel();
    let (calls, group) = custody_task(custody, Arc::new(ObserveTask(sender)));
    let item = thread_post(97);
    let OutboxQueuedWrite::Workspace(request) = item.payload else {
        panic!("thread post fixture required");
    };
    let message_id: MessageId = "019f0000-0000-7000-8000-000000000097".parse().unwrap();
    let query = RequestStatusQuery {
        scope: RequestScope::Workspace(request.workspace_id.clone().unwrap()),
        request_id: item.request.clone(),
    };

    let mut caller: Pin<Box<dyn Future<Output = ()> + Send + '_>> = match read {
        AbandonedRead::MessageStatus => Box::pin(async {
            let _ = calls.message_status(item.caller.clone(), message_id).await;
        }),
        AbandonedRead::RequestStatus => Box::pin(async {
            let _ = calls.request_status(item.caller.clone(), query).await;
        }),
    };
    tokio::select! {
        () = lane.submitted.notified() => {}
        () = &mut caller => panic!("the held lane cannot answer the read"),
    }
    drop(caller);

    // Each worker round trip lets the woken tool task observe its closed reply.
    let mut round_trips = 0;
    while withdrawal.try_recv().is_err() && round_trips < 8 {
        calls.pending_writes(item.caller.clone()).await.unwrap();
        round_trips += 1;
    }
    assert!(
        round_trips < 8,
        "an abandoned remote read must drop its lane command instead of holding it"
    );
    group.request_stop();
    group.join().await.unwrap();
}

#[tokio::test]
async fn an_abandoned_immediate_read_withdraws_its_lane_command() {
    abandoned_remote_read_withdraws_its_lane_command(AbandonedRead::MessageStatus).await;
}

#[tokio::test]
async fn an_abandoned_status_read_withdraws_its_lane_command() {
    abandoned_remote_read_withdraws_its_lane_command(AbandonedRead::RequestStatus).await;
}

#[tokio::test]
async fn a_caller_gone_before_task_admission_leaves_no_outbox_row() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine_local.sqlite");
    let clock = manual_clock(1_763_380_780_000);
    let machine: MachineId = "019f0000-0000-7000-8000-000000000011".parse().unwrap();
    let lane = Arc::new(ScriptedBatchLane::new(
        new_admission(machine.clone(), clock.clone()),
        clock.clone(),
        Default::default(),
    ));
    let outbox = OutboxWork::new(Box::new(open_outbox(&path).await), clock.clone())
        .with_session_proof(crate::fixture_session_proof::fixture_session_proof());
    let inbox = RecipientInbox::new(
        InboxStore::new(MachineLocalStore::open(&path).await.unwrap()),
        machine,
        Arc::new(KnownRecipient),
        clock.clone(),
    );
    let custody = CustodyLink::new(lane.clone(), clock, Arc::new(NoFlushJitter), outbox, inbox);
    let (sender, _events) = mpsc::unbounded_channel();
    let (calls, group) = custody_task(custody, Arc::new(ObserveTask(sender)));
    let item = thread_post(99);
    let OutboxQueuedWrite::Workspace(request) = item.payload else {
        panic!("thread post fixture required");
    };

    let mut submission =
        Box::pin(calls.submit(item.caller.clone(), SubmissionPayload::Workspace(request)));
    assert!(
        poll_fn(|context| Poll::Ready(submission.as_mut().poll(context)))
            .await
            .is_pending()
    );
    drop(submission);

    assert!(
        calls.pending_writes(item.caller).await.unwrap().is_empty(),
        "a caller lost before admission cannot leave a row"
    );
    assert!(lane.batch_commands().is_empty());
    group.request_stop();
    group.join().await.unwrap();
}

#[tokio::test]
async fn a_caller_gone_after_the_insert_still_has_its_write_flushed_and_answered() {
    let campaign = FaultCampaign::start().await;
    let gate = campaign.faults.hold_next_insert_commit();
    let peer = campaign.peer;
    let clock = campaign.clock;
    let (sender, mut events) = mpsc::unbounded_channel();
    let (calls, group) = custody_task(campaign.custody, Arc::new(ObserveTask(sender)));
    let item = thread_post(62);
    let OutboxQueuedWrite::Workspace(request) = item.payload else {
        panic!("thread post fixture required");
    };
    let query = RequestStatusQuery {
        scope: RequestScope::Workspace(request.workspace_id.clone().unwrap()),
        request_id: item.request.clone(),
    };
    let mut submission =
        Box::pin(calls.submit(item.caller.clone(), SubmissionPayload::Workspace(request)));
    assert!(
        poll_fn(|context| Poll::Ready(submission.as_mut().poll(context)))
            .await
            .is_pending()
    );
    gate.committed.notified().await;
    let mut store = open_outbox(&campaign.root.path().join("machine_local.sqlite")).await;
    assert!(matches!(
        store
            .request_status(&item.caller, &item.request)
            .await
            .unwrap(),
        OutboxRequestStatus::InOutbox { .. }
    ));
    drop(submission);
    gate.release.notify_one();

    assert!(
        matches!(
            calls
                .request_status(item.caller.clone(), query.clone())
                .await,
            CustodyRequestStatus::InOutbox { .. }
        ),
        "the worker must retain committed work after the caller leaves"
    );
    clock
        .not_due_check_now(ClockInstant::ZERO.after(Duration::from_secs(20)))
        .await;
    clock.advance(Duration::from_secs(20)).unwrap();
    let observed = events.recv().await.unwrap();
    assert!(matches!(observed, CustodyTaskEvent::Flush(report)
        if matches!(report.answered.as_slice(), [answer] if answer.request == item.request)));
    assert!(matches!(
        calls.request_status(item.caller, query).await,
        CustodyRequestStatus::Answered(_)
    ));
    assert_eq!(peer.batch_commands().len(), 1);
    group.request_stop();
    group.join().await.unwrap();
}
