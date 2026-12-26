//! Read a real custody page and check what is observed and what remains waiting.
use super::{
    batch_limits::custody_with_store,
    batch_replay::{ScriptedBatchLane, new_admission},
    board_notice_fixtures::{before_first_mark, direct_offer, keep, session},
    custody_task::ObserveTask,
    direct_message_v4_cases::{handoff, open_inbox},
};
use std::sync::Arc;
use switchboard_message_custody::{
    custody_task::custody_task,
    fallback_nudge::{FallbackNudgePort, WaitingFallbackBatch},
    handover_notice::{ManagedNoticePort, ManagedNoticeRun, NoticeDeferred, NoticeFuture},
    inbox_read::AdmittedLocalSession,
};
use tokio::sync::mpsc;
use workspace_ids::{ApprovalRequestId, MessageId, SessionRef};

struct Reads(mpsc::UnboundedSender<(SessionRef, Vec<MessageId>)>);
impl ManagedNoticePort for Reads {
    fn fallback_nudge(&self) -> Option<&dyn FallbackNudgePort> {
        Some(self)
    }
    fn ready<'a>(
        &'a self,
        _: &'a SessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        Box::pin(std::future::ready(Err(NoticeDeferred::NotOpen)))
    }
}
impl FallbackNudgePort for Reads {
    fn enqueue_waiting(&self, _: WaitingFallbackBatch) {}
    fn notify_inbox_read(&self, target: &SessionRef, ids: &[MessageId]) {
        self.0.send((target.clone(), ids.to_vec())).unwrap();
    }
    fn notify_approvals_observed(&self, _: &SessionRef, _: &[ApprovalRequestId]) {}
}
#[tokio::test]
async fn rex_observer_only_sees_returned_ids_and_only_those_become_seen() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine.sqlite");
    let clock = before_first_mark();
    let id = "019f0000-0000-7000-8000-0000000000c1";
    keep(
        &database,
        &clock,
        vec![
            direct_offer(id, "alpha"),
            direct_offer("019f0000-0000-7000-8000-0000000000c2", "bravo"),
        ],
    )
    .await;
    let target = session("alpha");
    let machine = target.machine_id.clone();
    let lane = Arc::new(ScriptedBatchLane::new(
        new_admission(machine.clone(), clock.clone()),
        clock.clone(),
        Default::default(),
    ));
    lane.set_connected(None);
    let (send, mut reads) = mpsc::unbounded_channel();
    let custody = custody_with_store(&database, lane, clock.clone(), clock, machine)
        .await
        .with_notice_port(Arc::new(Reads(send)));
    let (events, _receiver) = mpsc::unbounded_channel();
    let (calls, group) = custody_task(custody, Arc::new(ObserveTask(events)));
    let page = calls
        .read_inbox(
            AdmittedLocalSession::admitted_by_local_session_directory(target.clone()),
            20,
        )
        .await
        .unwrap();
    assert_eq!(page.messages().len(), 1);
    assert_eq!(
        reads.try_recv().unwrap(),
        (target, vec![id.parse().unwrap()])
    );
    group.request_stop();
    group.join().await.unwrap();
    let mut store = open_inbox(&database).await;
    assert!(matches!(
        handoff(&mut store, id).await,
        switchboard_machine_core_store::DirectHandoff::Seen { .. }
    ));
    assert_eq!(
        handoff(&mut store, "019f0000-0000-7000-8000-0000000000c2").await,
        switchboard_machine_core_store::DirectHandoff::Waiting
    );
}
