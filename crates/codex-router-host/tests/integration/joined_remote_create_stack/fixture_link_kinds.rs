//! The other `CallMac` kinds a joined Mac announces beside approval notices
//! (`approvals/DEL-15` V14), so one shared socket carries all four:
//! - `CreateSession`: the supervisor's real executor, behind a case-controlled hold so a case
//!   can keep creates occupying the link's call slots;
//! - `DeliverEnding`: the real approval link bridge, with no approval custody attached, so it
//!   answers every ending `holderNotReady` on the live link;
//! - `StartScheduleRun`: a scripted executor that hands each admitted start to the case and
//!   keeps its run open, behind the real schedule driver and its attempt store.

use std::sync::Arc;

use central_link_protocol::session_create_rpc::{
    CreateSessionTarget, ExecuteCreateSession, ExecuteCreateSessionReply,
};
use futures_util::future::BoxFuture;
use router_clock::RuntimeClock;
use switchboard_coordination_ports::schedule_tools::StartScheduleRun;
use switchboard_message_system::{
    ApprovalLinkBridge,
    remote_create_port::RemoteCreateExecutionPort,
    schedule_run_port::{ScheduleRunExecutionPort, ScheduleRunFuture, ScheduleRunReporter},
};
use tokio::sync::{Mutex, mpsc, watch};

/// A case's hold in front of one Host executor. Open unless a case closes it.
pub(in super::super) struct CallHold {
    closed: watch::Sender<bool>,
    arrived: watch::Sender<usize>,
}

impl CallHold {
    fn open() -> Arc<Self> {
        Arc::new(Self {
            closed: watch::channel(false).0,
            arrived: watch::channel(0).0,
        })
    }

    /// Every later call waits at the hold until [`Self::release`].
    pub(in super::super) fn close(&self) {
        self.closed.send_replace(true);
    }

    pub(in super::super) fn release(&self) {
        self.closed.send_replace(false);
    }

    /// How many calls have reached the hold.
    pub(in super::super) fn arrived(&self) -> usize {
        *self.arrived.borrow()
    }

    /// Resolves once `count` calls in all have reached the hold.
    pub(in super::super) async fn until_arrived(&self, count: usize) {
        let _ = self
            .arrived
            .subscribe()
            .wait_for(|arrived| *arrived >= count)
            .await;
    }

    async fn pass(&self) {
        self.arrived.send_modify(|arrived| *arrived += 1);
        let _ = self.closed.subscribe().wait_for(|closed| !closed).await;
    }
}

struct HeldCreates {
    hold: Arc<CallHold>,
    host: Arc<dyn RemoteCreateExecutionPort>,
}

impl RemoteCreateExecutionPort for HeldCreates {
    fn execute_create_session(
        &self,
        target: CreateSessionTarget,
        request: ExecuteCreateSession,
    ) -> BoxFuture<'static, ExecuteCreateSessionReply> {
        let hold = Arc::clone(&self.hold);
        let host = Arc::clone(&self.host);
        Box::pin(async move {
            hold.pass().await;
            host.execute_create_session(target, request).await
        })
    }
}

/// Hands each admitted start to the case and keeps the run open until the Mac stops.
struct OfferedStarts(mpsc::UnboundedSender<StartScheduleRun>);

impl ScheduleRunExecutionPort for OfferedStarts {
    fn execute<'run>(
        &'run self,
        start: StartScheduleRun,
        _reporter: &'run dyn ScheduleRunReporter,
    ) -> ScheduleRunFuture<'run> {
        Box::pin(async move {
            let _ = self.0.send(start);
            std::future::pending::<()>().await;
        })
    }
}

/// The case's handles on the other call kinds of one joined Mac.
pub(in super::super) struct LinkKinds {
    /// The hold in front of the supervisor's create executor.
    pub(in super::super) create_hold: Arc<CallHold>,
    /// The approval link bridge the message system serves `DeliverEnding` through.
    pub(in super::super) approval_link: ApprovalLinkBridge,
    starts: Mutex<mpsc::UnboundedReceiver<StartScheduleRun>>,
}

/// The executors a joined Mac's message system is composed with.
pub(super) struct LinkExecutors {
    pub(super) remote_create: Arc<dyn RemoteCreateExecutionPort>,
    pub(super) schedule_runs: Arc<dyn ScheduleRunExecutionPort>,
}

impl LinkKinds {
    pub(super) fn compose(
        host_creates: Arc<dyn RemoteCreateExecutionPort>,
        clock: Arc<dyn RuntimeClock>,
    ) -> (Self, LinkExecutors) {
        let create_hold = CallHold::open();
        let (offered, starts) = mpsc::unbounded_channel();
        (
            Self {
                create_hold: Arc::clone(&create_hold),
                approval_link: ApprovalLinkBridge::new(clock),
                starts: Mutex::new(starts),
            },
            LinkExecutors {
                remote_create: Arc::new(HeldCreates {
                    hold: create_hold,
                    host: host_creates,
                }),
                schedule_runs: Arc::new(OfferedStarts(offered)),
            },
        )
    }

    /// The next schedule start the Mac admitted and handed to its executor.
    pub(in super::super) async fn next_start(&self) -> Option<StartScheduleRun> {
        self.starts.lock().await.recv().await
    }
}
