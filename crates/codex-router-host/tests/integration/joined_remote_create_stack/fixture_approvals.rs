//! The parent-session approval parts of one joined Mac (`approvals/DEL-15`), composed as the
//! Host composes them: `ApprovalOperations` over the real `ApprovalCoordinator`, the Mac's
//! own work link and the supervisor's session-proof owner, admitting only sessions this Mac's
//! provider store holds. The prompt tap, through which a case sees every prompt the scripted
//! peer receives and decides when its turn ends. And a hold at the Host's notice port.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "Joined E2E fixture fails immediately on broken setup preconditions."
)]

use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use codex_router_host::ExternalProviderSupervisor;
use collaboration_protocol::{EndpointRef, SessionId, SessionRef};
use collaboration_service::collaboration_application::{
    approval_operations::ApprovalOperations,
    message_operations::{MessageSessionDirectory, MessageSessionPresence, V0MessageAdmission},
};
use futures_util::future::BoxFuture;
use provider_session_machines::approval_notice_queue::DrainSettlement;
use router_clock::RuntimeClock;
use serde_json::Value;
use switchboard_message_system::{
    approval_notice_driver::{
        ApprovalNoticeDelivery, ApprovalNoticeDeliveryPort, ApprovalRequestId, CentralSessionId,
    },
    approval_tool_port::ApprovalCoordinator,
    test_support::RunningFixtureMac,
    wake_tool_port::{
        AdmittedLocalSession, LocalSessionCentralProof, LocalSessionProofProvider,
        WakeOperationFuture,
    },
};
use switchboard_session_registration::WakeSessionProof;
use switchboard_session_store::ProviderOperationStore;
use tokio::{
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader},
    net::{UnixListener, UnixStream},
    sync::{Mutex, watch},
};
use workspace_ids::MachineId;

/// Admits a reported session only when this Mac's provider store holds it.
struct ProviderStoreSessions {
    endpoints: Vec<EndpointRef>,
    store: Arc<Mutex<ProviderOperationStore>>,
}

impl MessageSessionDirectory for ProviderStoreSessions {
    fn lookup<'lookup>(
        &'lookup self,
        session_id: &'lookup switchboard_coordination_ports::message_tools::SessionId,
    ) -> Pin<Box<dyn Future<Output = MessageSessionPresence> + Send + 'lookup>> {
        Box::pin(async move {
            let Ok(local) = SessionId::try_from(session_id.as_str().to_owned()) else {
                return MessageSessionPresence::UnknownSession;
            };
            let mut store = self.store.lock().await;
            for endpoint in &self.endpoints {
                let target = SessionRef {
                    endpoint: endpoint.clone(),
                    session_id: local.clone(),
                };
                match store.session_record(&target).await {
                    Ok(Some(_)) => return MessageSessionPresence::KnownOnce,
                    Ok(None) => {}
                    Err(_) => return MessageSessionPresence::CouldNotTell,
                }
            }
            MessageSessionPresence::UnknownSession
        })
    }
}

/// The supervisor's session-proof owner, counting every lookup the approval unit makes, so a
/// case can show a refused call never looked a proof up.
pub(in super::super) struct CountedProofs {
    proofs: WakeSessionProof,
    lookups: AtomicUsize,
}

impl CountedProofs {
    /// How many proofs the approval unit has looked up.
    pub(in super::super) fn lookups(&self) -> usize {
        self.lookups.load(Ordering::SeqCst)
    }
}

impl LocalSessionProofProvider for CountedProofs {
    fn proof_for<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
    ) -> WakeOperationFuture<'call, Option<LocalSessionCentralProof>> {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        self.proofs.proof_for(caller)
    }
}

/// The approval family a Host composes for this Mac, and its counted proof owner.
pub(super) fn approval_operations(
    mac: &RunningFixtureMac,
    supervisor: &ExternalProviderSupervisor,
    machine_id: MachineId,
    endpoints: Vec<EndpointRef>,
    store: Arc<Mutex<ProviderOperationStore>>,
    clock: Arc<dyn RuntimeClock>,
) -> (ApprovalOperations, Arc<CountedProofs>) {
    let admission = Arc::new(V0MessageAdmission::new(
        machine_id.as_str().parse().unwrap(),
        Arc::new(ProviderStoreSessions { endpoints, store }),
    ));
    let proofs = Arc::new(CountedProofs {
        proofs: supervisor.session_proof_for_test(),
        lookups: AtomicUsize::new(0),
    });
    let coordinator = ApprovalCoordinator::new(
        mac.system.central_calls(),
        Arc::clone(&proofs) as Arc<dyn LocalSessionProofProvider>,
        clock.clone(),
    );
    (
        ApprovalOperations::new(admission, Arc::new(coordinator), clock),
        proofs,
    )
}

/// A case's hold at the Host's notice port: the link, demux, notice lane and writer in front of
/// it are the real ones, and so is the Host port behind it. Open unless a case closes it.
pub(in super::super) struct NoticeHold {
    closed: watch::Sender<bool>,
    release_one: tokio::sync::Notify,
    arrived: watch::Sender<usize>,
    /// Every request the Host port was asked to deliver, in arrival order.
    asked: std::sync::Mutex<Vec<ApprovalRequestId>>,
    /// What the real Host port answered for each request, in answer order.
    answered: std::sync::Mutex<Vec<(ApprovalRequestId, ApprovalNoticeDelivery)>>,
}

impl NoticeHold {
    fn open() -> Arc<Self> {
        Arc::new(Self {
            closed: watch::channel(false).0,
            release_one: tokio::sync::Notify::new(),
            arrived: watch::channel(0).0,
            asked: std::sync::Mutex::default(),
            answered: std::sync::Mutex::default(),
        })
    }

    /// Every request the Host port was asked to deliver, in arrival order.
    pub(in super::super) fn host_asked(&self) -> Vec<ApprovalRequestId> {
        self.asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Every answer the real Host port gave behind the hold, in answer order.
    pub(in super::super) fn host_answers(
        &self,
    ) -> Vec<(ApprovalRequestId, ApprovalNoticeDelivery)> {
        self.answered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Every later notice waits at the port until [`Self::release`].
    pub(in super::super) fn close(&self) {
        self.closed.send_replace(true);
    }

    pub(in super::super) fn release(&self) {
        self.closed.send_replace(false);
    }

    pub(in super::super) fn release_one(&self) {
        self.release_one.notify_one();
    }

    /// How many notices in all have reached the port.
    pub(in super::super) fn arrived(&self) -> usize {
        *self.arrived.borrow()
    }

    /// Resolves once `count` notices in all have reached the port.
    pub(in super::super) async fn until_arrived(&self, count: usize) {
        let _ = self
            .arrived
            .subscribe()
            .wait_for(|arrived| *arrived >= count)
            .await;
    }
}

struct HeldNoticePort {
    hold: Arc<NoticeHold>,
    host: Arc<dyn ApprovalNoticeDeliveryPort>,
}

impl ApprovalNoticeDeliveryPort for HeldNoticePort {
    fn deliver_notice(
        &self,
        session: CentralSessionId,
        request_id: ApprovalRequestId,
    ) -> BoxFuture<'static, ApprovalNoticeDelivery> {
        let hold = Arc::clone(&self.hold);
        let host = Arc::clone(&self.host);
        Box::pin(async move {
            hold.asked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(request_id.clone());
            hold.arrived.send_modify(|arrived| *arrived += 1);
            let mut closed = hold.closed.subscribe();
            tokio::select! {
                _ = closed.wait_for(|closed| !closed) => {}
                () = hold.release_one.notified() => {}
            }
            let answered = host.deliver_notice(session, request_id.clone()).await;
            hold.answered
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((request_id, answered));
            answered
        })
    }
}

/// One pause point inside the Host's notice port. Every delivery passes through it; only the
/// one arrival after [`Self::hold_next`] waits there, until [`Self::release`].
pub(in super::super) struct NoticePause {
    armed: std::sync::Mutex<bool>,
    open: watch::Sender<bool>,
    /// The ids each arrival carried, and whether it was the held one, in arrival order.
    arrivals: watch::Sender<Vec<(Vec<ApprovalRequestId>, bool)>>,
}

impl NoticePause {
    fn open() -> Self {
        Self {
            armed: std::sync::Mutex::new(false),
            open: watch::channel(true).0,
            arrivals: watch::channel(Vec::new()).0,
        }
    }

    fn pass(&self, ids: Vec<ApprovalRequestId>) -> BoxFuture<'static, ()> {
        let held = std::mem::take(
            &mut *self
                .armed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        let mut open = self.open.subscribe();
        self.arrivals
            .send_modify(|arrivals| arrivals.push((ids, held)));
        Box::pin(async move {
            if held {
                let _ = open.wait_for(|open| *open).await;
            }
        })
    }

    /// The next arrival waits here until [`Self::release`].
    pub(in super::super) fn hold_next(&self) {
        self.open.send_replace(false);
        *self
            .armed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
    }

    pub(in super::super) fn release(&self) {
        self.open.send_replace(true);
    }

    /// The ids of the held arrival, once it is here.
    pub(in super::super) async fn until_held(&self) -> Vec<ApprovalRequestId> {
        let mut arrivals = self.arrivals.subscribe();
        let seen = arrivals
            .wait_for(|arrivals| arrivals.iter().any(|(_, held)| *held))
            .await
            .unwrap();
        seen.iter().find(|(_, held)| *held).unwrap().0.clone()
    }

    /// The ids of every arrival so far, in arrival order.
    pub(in super::super) fn arrivals(&self) -> Vec<Vec<ApprovalRequestId>> {
        self.arrivals
            .borrow()
            .iter()
            .map(|(ids, _)| ids.clone())
            .collect()
    }
}

/// The Host notice port's pause points: after a notice resolved a busy run and before it is
/// kept, after the watcher took a batch and before its prompt is submitted, after that
/// submission ended and before its settlement, before a wake load attempt, and before a wake
/// handoff. Every settlement a real submission produced is recorded with its batch.
pub(in super::super) struct NoticePauses {
    pub(in super::super) before_retain: NoticePause,
    pub(in super::super) before_drain_submits: NoticePause,
    pub(in super::super) before_drain_settles: NoticePause,
    pub(in super::super) before_wake_load: NoticePause,
    pub(in super::super) before_wake_handoff: NoticePause,
    settlements: std::sync::Mutex<Vec<(Vec<ApprovalRequestId>, DrainSettlement)>>,
}

impl NoticePauses {
    pub(super) fn open() -> Arc<Self> {
        Arc::new(Self {
            before_retain: NoticePause::open(),
            before_drain_submits: NoticePause::open(),
            before_drain_settles: NoticePause::open(),
            before_wake_load: NoticePause::open(),
            before_wake_handoff: NoticePause::open(),
            settlements: std::sync::Mutex::default(),
        })
    }

    /// Every batch a drain submitted, with how its submission ended, in settlement order.
    pub(in super::super) fn settlements(&self) -> Vec<(Vec<ApprovalRequestId>, DrainSettlement)> {
        self.settlements
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Asserts the drain handed `first` back as a busy race and then accepted `last`, the
    /// settlements in between handing `last` back unchanged. An earlier send on the run can
    /// still hold its binding when the run turns idle; the batch then waits for that hold to
    /// be released and is tried again as it was, so how often depends on load, never what.
    #[track_caller]
    pub(in super::super) fn assert_handed_back_then_accepted(
        &self,
        first: &[ApprovalRequestId],
        last: &[ApprovalRequestId],
    ) {
        let settlements = self.settlements();
        let [handed_back, retried @ .., accepted] = settlements.as_slice() else {
            panic!("expected a hand-back and an acceptance: {settlements:?}");
        };
        assert_eq!(
            handed_back,
            &(first.to_vec(), DrainSettlement::BusyRace),
            "{settlements:?}"
        );
        assert_eq!(
            accepted,
            &(last.to_vec(), DrainSettlement::Accepted),
            "{settlements:?}"
        );
        assert!(
            retried
                .iter()
                .all(|retry| retry == &(last.to_vec(), DrainSettlement::BusyRace)),
            "{settlements:?}"
        );
    }
}

impl codex_router_host::NoticeDeliveryPauses for NoticePauses {
    fn before_retain(&self, request_id: &ApprovalRequestId) -> BoxFuture<'static, ()> {
        self.before_retain.pass(vec![request_id.clone()])
    }

    fn before_drain_submits(&self, batch: &[ApprovalRequestId]) -> BoxFuture<'static, ()> {
        self.before_drain_submits.pass(batch.to_vec())
    }

    fn before_drain_settles(
        &self,
        batch: &[ApprovalRequestId],
        settlement: DrainSettlement,
    ) -> BoxFuture<'static, ()> {
        self.settlements
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((batch.to_vec(), settlement));
        self.before_drain_settles.pass(batch.to_vec())
    }

    fn before_wake_load(
        &self,
        _session: &CentralSessionId,
        _attempt: u32,
    ) -> BoxFuture<'static, ()> {
        self.before_wake_load.pass(Vec::new())
    }

    fn before_wake_handoff(
        &self,
        _session: &CentralSessionId,
        _attempt: u32,
    ) -> BoxFuture<'static, ()> {
        self.before_wake_handoff.pass(Vec::new())
    }
}

/// Case-controlled `LiveSessionOwnershipCheck` for the joined stack (defaults to `NotLive`).
pub(in super::super) struct SwitchableOwnership(
    std::sync::Mutex<codex_router_host::LiveSessionOwnership>,
);

impl SwitchableOwnership {
    pub(super) fn not_live() -> Arc<Self> {
        Arc::new(Self(std::sync::Mutex::new(
            codex_router_host::LiveSessionOwnership::NotLive,
        )))
    }

    pub(in super::super) fn set(&self, state: codex_router_host::LiveSessionOwnership) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = state;
    }
}

impl codex_router_host::LiveSessionOwnershipCheck for SwitchableOwnership {
    fn check<'a>(
        &'a self,
        _target: &'a SessionRef,
    ) -> collaboration_contracts::DeliveryFuture<'a, codex_router_host::LiveSessionOwnership> {
        let state = *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Box::pin(async move { Ok(state) })
    }
}

/// Real `ClaudePeerMessageWriter` that records prompts delivered through the real
/// `ClaudeCodeSessionRegistry` + `ClaudePeerTerminals` stack.
pub(in super::super) struct RecordingClaudePeerWriter {
    received: std::sync::Mutex<Vec<String>>,
}

impl RecordingClaudePeerWriter {
    pub(in super::super) fn new() -> Arc<Self> {
        Arc::new(Self {
            received: std::sync::Mutex::default(),
        })
    }

    pub(in super::super) fn received_prompts(&self) -> Vec<String> {
        self.received
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl codex_router_host::ClaudePeerMessageWriter for RecordingClaudePeerWriter {
    fn write_user_message<'call>(
        &'call self,
        _peer: &'call claude_code_peer_messaging::PeerSessionRecord,
        message: &'call str,
    ) -> codex_router_host::PeerWriteFuture<'call> {
        self.received
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(message.to_owned());
        Box::pin(std::future::ready(
            claude_code_peer_messaging::PeerSocketWriteOutcome::Written,
        ))
    }
}

/// Writes a live writable Claude terminal record (`<pid>.json`) into `dir`.
pub(in super::super) fn seed_writable_claude_peer(dir: &std::path::Path, session_id: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let pid = std::process::id();
    let record = serde_json::json!({
        "pid": pid,
        "sessionId": session_id,
        "startedAt": 4_102_444_800_000_i64,
        "peerProtocol": 1,
        "messagingSocketPath": dir.join("peer.sock"),
    });
    std::fs::write(dir.join(format!("{pid}.json")), record.to_string()).unwrap();
}

/// Writes an unreadable live Claude terminal record (`<pid>.json`) into `dir` so
/// `ClaudeCodeSessionRegistry::lookup` returns `Err(PeerRegistryError::LiveUnreadable)`.
pub(in super::super) fn seed_unreadable_claude_peer(dir: &std::path::Path) {
    std::fs::create_dir_all(dir).unwrap();
    let pid = std::process::id();
    std::fs::write(dir.join(format!("{pid}.json")), "{unreadable").unwrap();
}

/// Removes all peer records from `dir` so `ClaudeCodeSessionRegistry::lookup` sees `Absent`.
pub(in super::super) fn clear_claude_peers(dir: &std::path::Path) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The Host's notice port behind a case-controlled hold.
pub(super) fn held_notice_port(
    host: Arc<dyn ApprovalNoticeDeliveryPort>,
) -> (Arc<dyn ApprovalNoticeDeliveryPort>, Arc<NoticeHold>) {
    let hold = NoticeHold::open();
    (
        Arc::new(HeldNoticePort {
            hold: Arc::clone(&hold),
            host,
        }),
        hold,
    )
}

/// One prompt the scripted peer received, holding its turn open until released.
pub(in super::super) struct TappedPrompt {
    pub(in super::super) session_id: String,
    pub(in super::super) text: String,
    connection: UnixStream,
}

impl TappedPrompt {
    /// Ends the prompt's turn: the peer answers `end_turn`.
    pub(in super::super) async fn release(mut self) {
        self.connection.write_all(b"release\n").await.unwrap();
        self.connection.shutdown().await.unwrap();
    }
}

/// The case's end of the peer's prompt tap. Each prompt arrives on its own connection.
pub(in super::super) struct PromptTap {
    listener: UnixListener,
}

impl PromptTap {
    pub(super) fn listen(path: &PathBuf) -> Self {
        Self {
            listener: UnixListener::bind(path).unwrap(),
        }
    }

    /// True when, after the runtime has had turns to run every ready task, no prompt is
    /// waiting at the tap.
    pub(in super::super) async fn none_waiting(&self) -> bool {
        for _ in 0..1_024 {
            tokio::task::yield_now().await;
        }
        futures_util::FutureExt::now_or_never(self.listener.accept()).is_none()
    }

    /// The next prompt the peer received; its turn stays open until it is released.
    pub(in super::super) async fn next(&self) -> TappedPrompt {
        let (connection, _) = self.listener.accept().await.unwrap();
        let mut reader = BufReader::new(connection);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let reported: Value = serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("the peer reported {line:?}: {error}"));
        TappedPrompt {
            session_id: reported["sessionId"].as_str().unwrap().to_owned(),
            text: reported["text"].as_str().unwrap().to_owned(),
            connection: reader.into_inner(),
        }
    }
}
