//! Read a real custody page and check what is observed and what remains waiting.
use super::{
    batch_limits::custody_with_store,
    batch_replay::{ScriptedBatchLane, new_admission},
    board_notice_fixtures::{before_first_mark, direct_offer, keep, session},
    custody_task::ObserveTask,
    direct_message_v4_cases::{handoff, open_inbox},
};
use std::{future::Future, sync::Arc};
use switchboard_machine_core_store::DirectHandoff;
use switchboard_message_custody::{
    custody_task::{CustodyRunGroup, CustodyTaskHandle, custody_task},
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
const FOR_ALPHA: &str = "019f0000-0000-7000-8000-0000000000c1";
const FOR_BRAVO: &str = "019f0000-0000-7000-8000-0000000000c2";

type ReadsSeenByRex = mpsc::UnboundedReceiver<(SessionRef, Vec<MessageId>)>;

/// Custody without a link that holds one message for alpha and one for bravo, and tells an
/// observer what was read.
async fn custody_with_observer(
    database: &std::path::Path,
) -> (CustodyTaskHandle, CustodyRunGroup, ReadsSeenByRex) {
    let clock = before_first_mark();
    keep(
        database,
        &clock,
        vec![
            direct_offer(FOR_ALPHA, "alpha"),
            direct_offer(FOR_BRAVO, "bravo"),
        ],
    )
    .await;
    let machine = session("alpha").machine_id;
    let lane = Arc::new(ScriptedBatchLane::new(
        new_admission(machine.clone(), clock.clone()),
        clock.clone(),
        Default::default(),
    ));
    lane.set_connected(None);
    let (send, reads) = mpsc::unbounded_channel();
    let custody = custody_with_store(database, lane, clock.clone(), clock, machine)
        .await
        .with_notice_port(Arc::new(Reads(send)));
    let (events, _receiver) = mpsc::unbounded_channel();
    let (calls, group) = custody_task(custody, Arc::new(ObserveTask(events)));
    (calls, group, reads)
}

fn caller(name: &str) -> AdmittedLocalSession {
    AdmittedLocalSession::admitted_by_local_session_directory(session(name))
}

#[tokio::test]
async fn rex_observer_only_sees_returned_ids_and_only_those_become_seen() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine.sqlite");
    let (calls, group, mut reads) = custody_with_observer(&database).await;

    let page = calls.read_inbox(caller("alpha"), 20).await.unwrap();
    // Custody answers one caller at a time, so the first read is fully handled by now.
    let empty = calls.read_inbox(caller("charlie"), 20).await.unwrap();

    assert_eq!(page.messages().len(), 1);
    assert!(empty.messages().is_empty());
    assert_eq!(
        reads.try_recv().unwrap(),
        (session("alpha"), vec![FOR_ALPHA.parse().unwrap()])
    );
    assert!(reads.try_recv().is_err(), "an empty page is not a read");
    group.request_stop();
    group.join().await.unwrap();
    let mut store = open_inbox(&database).await;
    assert!(matches!(
        handoff(&mut store, FOR_ALPHA).await,
        DirectHandoff::Seen { .. }
    ));
    assert_eq!(handoff(&mut store, FOR_BRAVO).await, DirectHandoff::Waiting);
}

/// Rex would drop its nudge for a text nobody received.
#[tokio::test]
async fn rex_observer_hears_nothing_of_a_read_whose_caller_is_gone() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine.sqlite");
    let (calls, group, mut reads) = custody_with_observer(&database).await;

    let admission = calls.reserve().await.unwrap();
    let mut answer = Box::pin(admission.read_inbox(caller("alpha"), 20).resolve());
    let mut waiting = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(answer.as_mut().poll(&mut waiting).is_pending());
    drop(answer);
    let page = calls.read_inbox(caller("bravo"), 20).await.unwrap();
    calls.read_inbox(caller("charlie"), 20).await.unwrap();

    assert_eq!(page.messages().len(), 1);
    assert_eq!(
        reads.try_recv().unwrap(),
        (session("bravo"), vec![FOR_BRAVO.parse().unwrap()])
    );
    assert!(reads.try_recv().is_err());
    group.request_stop();
    group.join().await.unwrap();
}
