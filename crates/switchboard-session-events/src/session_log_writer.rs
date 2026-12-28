//! The session log's one writer (D32, D40, R47, R48).
//!
//! One task owns the log's store. It seals waiting requests into groups and forces one
//! transaction at a time. A request that breaks a group is isolated by forcing the requests
//! individually, in order. A busy or full file is reported to all requests in the group.
//! Nothing is confirmed unless its group's forced commit succeeds; an uncertain commit is
//! matched by the exact event ids before anyone is answered. Readers and writes wait on the
//! startup repair (R40) through the readiness gate.

use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
};

use router_clock::{ClockInstant, RuntimeClock};
use switchboard_session_log::{
    DraftRefusal, DraftRowInput, DraftSaved, DraftText, NewSessionLogEvent, SavedSessionLogEvent,
    SessionLogEventContext, SessionLogEventId, SessionLogEventPayload, SessionLogEventRefusal,
    SessionLogGroupError, SessionLogGroupMember, SessionLogHead, SessionLogHistoryId,
    SessionLogIdMint, SessionLogKey, SessionLogMemberOutcome, SessionLogRepairReport,
    SessionLogSessionInput, SessionLogStore, SessionLogStoreError, SessionLogTrouble,
    SessionRegistrationBinding, StoredSessionLogEvent,
};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;
use workspace_ids::{CentralSessionId, WorkspaceId};

use crate::recording_health::{
    BUSY_RECOVERY_PROBE_INTERVAL, HealthState, NewTurnAdmission, RecordingBehindReason,
    RecordingBudget, RecordingHealth,
};
use crate::session_saves::RetryDelay;

/// How many requests one group may hold, so a group's work and bytes stay bounded; the rest
/// ride the next group in arrival order.
const MAX_GROUP_MEMBERS: usize = 256;
/// How many times a group that met another connection's lock is tried before it is reported
/// busy; each try waits SQLite's own bounded busy wait, about 250 ms in all (A19).
const BUSY_ATTEMPTS: u32 = switchboard_session_log::BUSY_ATTEMPTS_WITHIN_A19;

/// Events saved by one forced group, with their durable numbers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionLogCommitted {
    pub history_id: SessionLogHistoryId,
    pub events: Vec<SavedSessionLogEvent>,
}

impl SessionLogCommitted {
    /// The highest durable event number this commit holds.
    #[must_use]
    pub fn durable_end(&self) -> Option<u64> {
        self.events.last().map(|event| event.event_number)
    }
}

/// Why events were not confirmed. A failed read can leave their commit uncertain.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SessionLogCommitFailure {
    #[error("the events were refused inside the save: {0}")]
    Refused(SessionLogEventRefusal),
    #[error("the session log could not save: {0:?}")]
    NotSaved(RecordingBehindReason),
    #[error("the session log's writer has stopped")]
    WriterStopped,
}

/// Why a draft save did not land; the journal is unchanged.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum DraftSaveFailure {
    #[error("the draft was refused inside the save: {0}")]
    Refused(DraftRefusal),
    #[error("the session log could not save the draft: {0:?}")]
    NotSaved(RecordingBehindReason),
    #[error("the session log's writer has stopped")]
    WriterStopped,
}

/// Why a read was not answered. A reader is never told a session is empty instead (R48).
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SessionLogReadError {
    #[error("the session log is still repairing after a restart")]
    Recovering,
    #[error("the session log is unavailable: {0:?}")]
    Unavailable(SessionLogTrouble),
}

impl From<SessionLogStoreError> for SessionLogReadError {
    fn from(error: SessionLogStoreError) -> Self {
        Self::Unavailable(error.trouble())
    }
}

/// Opens once startup repair has closed every open turn, item and wait; until then every
/// reader is refused and every save waits (R40).
#[derive(Clone)]
pub struct RecoveryReadinessGate {
    ready: watch::Receiver<bool>,
}

impl RecoveryReadinessGate {
    #[must_use]
    pub fn is_ready(&self) -> bool {
        *self.ready.borrow()
    }

    pub async fn wait_ready(&mut self) {
        let _closed = self.ready.wait_for(|ready| *ready).await;
    }
}

enum WriterRequest {
    Events {
        session: SessionLogKey,
        /// Gives the session its log in the same group if it has none.
        ensure: Option<SessionLogSessionInput>,
        /// Central's registration, recorded on the header in the same group.
        registration: Option<SessionRegistrationBinding>,
        events: Vec<NewSessionLogEvent>,
        queued_at: ClockInstant,
        /// Additional reserved timestamps coalesced into this single save request (R48).
        extra_queued_at: Vec<ClockInstant>,
        /// Live text steps paired with their causal event-count boundary (`0` before `events[0]`,
        /// `k` immediately after `events[k - 1]`), delivered inside `publish_saved` ONLY on commit.
        live_at_event_count: Vec<(usize, Vec<LiveTextStep>)>,
        reply: oneshot::Sender<Result<SessionLogCommitted, SessionLogCommitFailure>>,
    },
    Draft {
        input: DraftRowInput,
        queued_at: ClockInstant,
        reply: oneshot::Sender<Result<DraftSaved, DraftSaveFailure>>,
    },
}

impl WriterRequest {
    fn session(&self) -> &SessionLogKey {
        match self {
            Self::Events { session, .. } => session,
            Self::Draft { input, .. } => &input.session_key,
        }
    }

    fn queued_at(&self) -> ClockInstant {
        match self {
            Self::Events { queued_at, .. } | Self::Draft { queued_at, .. } => *queued_at,
        }
    }

    fn extra_queued_at(&self) -> &[ClockInstant] {
        match self {
            Self::Events {
                extra_queued_at, ..
            } => extra_queued_at,
            Self::Draft { .. } => &[],
        }
    }
}

type EventsReceipt = oneshot::Receiver<Result<SessionLogCommitted, SessionLogCommitFailure>>;

/// A request to save `events`, and the receiver of its answer.
fn events_request(
    session: SessionLogKey,
    ensure: Option<SessionLogSessionInput>,
    registration: Option<SessionRegistrationBinding>,
    events: Vec<NewSessionLogEvent>,
    queued_at: ClockInstant,
) -> (WriterRequest, EventsReceipt) {
    coalesced_events_request(
        session,
        ensure,
        registration,
        events,
        queued_at,
        Vec::new(),
        Vec::new(),
    )
}

/// A coalesced request carrying `events`, every reserved timestamp, and causal live-text steps.
fn coalesced_events_request(
    session: SessionLogKey,
    ensure: Option<SessionLogSessionInput>,
    registration: Option<SessionRegistrationBinding>,
    events: Vec<NewSessionLogEvent>,
    queued_at: ClockInstant,
    extra_queued_at: Vec<ClockInstant>,
    live_at_event_count: Vec<(usize, Vec<LiveTextStep>)>,
) -> (WriterRequest, EventsReceipt) {
    let (reply, receiver) = oneshot::channel();
    let request = WriterRequest::Events {
        session,
        ensure,
        registration,
        events,
        queued_at,
        extra_queued_at,
        live_at_event_count,
        reply,
    };
    (request, receiver)
}

#[path = "pending_save_work.rs"]
mod pending_save_work;
pub(crate) use pending_save_work::PendingSaveWork;
#[path = "draft_journal_writer.rs"]
pub(crate) mod draft_journal_writer;
#[path = "session_log_live.rs"]
mod session_log_live;
pub(crate) use session_log_live::LiveTextStep;
pub use session_log_live::{
    LivePartKind, LiveTextAddition, LiveTextRefusal, OpenPartText, SessionLiveChange,
    SessionLiveChanges, SessionLiveCut, SessionLiveEntry, SessionLiveSubscription,
};
#[path = "recording_progress.rs"]
mod recording_progress;
#[path = "session_log_commands.rs"]
mod session_log_commands;
#[path = "session_log_reads.rs"]
mod session_log_reads;

pub(crate) type WaitSubmission<'a> =
    std::pin::Pin<Box<dyn Future<Output = Result<(), SessionLogCommitFailure>> + Send + 'a>>;

/// Submit the wait and any pending tool description under the same ordering lock
/// as ordinary owner updates. Release the lock before awaiting the receipt.
pub(crate) trait ToolWaitSource: Send + Sync {
    fn history_replaced(&self) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + '_>>;

    fn submit_wait<'a>(
        &'a self,
        writer: &'a SessionLogWriter,
        session: SessionLogSessionInput,
        wait: NewSessionLogEvent,
    ) -> WaitSubmission<'a>;
}

/// The one writer of the Router's session log, shared by every session owner and custody.
pub struct SessionLogWriter {
    requests: mpsc::UnboundedSender<WriterRequest>,
    #[cfg(test)]
    reject_next_draft: std::sync::atomic::AtomicBool,
    #[cfg(any(test, feature = "test-support"))]
    queued_requests: Mutex<usize>,
    store: Arc<tokio::sync::Mutex<SessionLogStore>>,
    reader: tokio::sync::OnceCell<switchboard_session_log::SessionLogReader>,
    clock: Arc<dyn RuntimeClock>,
    ready: watch::Sender<bool>,
    health: Mutex<HealthState>,
    progress: watch::Sender<recording_progress::RecordingProgress>,
    budget: RecordingBudget,
    tool_waits: Mutex<BTreeMap<SessionLogKey, std::sync::Weak<dyn ToolWaitSource>>>,
    known_sessions: Mutex<BTreeMap<SessionLogKey, SessionLogHistoryId>>,
    ids: SessionLogIdMint,
    /// Saved events and live text, published in the order a reader joins (M20).
    live: session_log_live::SessionLogLive,
}

/// The writer's task; the composition root spawns it once.
pub struct SessionLogWriterTask {
    writer: Arc<SessionLogWriter>,
    requests: mpsc::UnboundedReceiver<WriterRequest>,
}

impl SessionLogWriter {
    /// Opens the log at `path`. The writer refuses readers and holds saves until
    /// [`Self::run_startup_recovery`] completes.
    pub async fn open(
        path: &Path,
        clock: Arc<dyn RuntimeClock>,
        budget: RecordingBudget,
    ) -> Result<(Arc<Self>, SessionLogWriterTask), SessionLogStoreError> {
        Ok(Self::with_store(
            SessionLogStore::open(path).await?,
            clock,
            budget,
        ))
    }

    /// Test support: a writer whose startup repair has run and whose task is running on the
    /// current runtime until it ends.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn open_running_for_test(
        path: &Path,
        clock: Arc<dyn RuntimeClock>,
    ) -> Result<Arc<Self>, SessionLogStoreError> {
        let (writer, task) = Self::open(path, clock, RecordingBudget::default()).await?;
        writer.run_startup_recovery().await?;
        tokio::spawn(task.run(CancellationToken::new()));
        Ok(writer)
    }

    /// Test support: the durability settings SQLite reports now on the writer's own connection,
    /// the one every group is committed through. Read right after a confirmed save, it is
    /// V36's witness that the commit just made was forced.
    ///
    /// # Errors
    ///
    /// The read's own failure.
    #[cfg(feature = "test-support")]
    pub async fn live_durability(
        &self,
    ) -> Result<switchboard_session_log::SessionLogDurability, SessionLogStoreError> {
        self.store.lock().await.durability().await
    }

    /// Wraps an opened store; the test harnesses use this to install a store probe.
    #[must_use]
    pub fn with_store(
        store: SessionLogStore,
        clock: Arc<dyn RuntimeClock>,
        budget: RecordingBudget,
    ) -> (Arc<Self>, SessionLogWriterTask) {
        let (requests, receiver) = mpsc::unbounded_channel();
        let writer = Arc::new(Self {
            requests,
            #[cfg(test)]
            reject_next_draft: Default::default(),
            #[cfg(any(test, feature = "test-support"))]
            queued_requests: Mutex::default(),
            store: Arc::new(tokio::sync::Mutex::new(store)),
            reader: tokio::sync::OnceCell::new(),
            clock,
            ready: watch::channel(false).0,
            health: Mutex::default(),
            progress: watch::channel(recording_progress::RecordingProgress::default()).0,
            budget,
            tool_waits: Mutex::default(),
            known_sessions: Mutex::default(),
            ids: SessionLogIdMint::new(),
            live: session_log_live::SessionLogLive::default(),
        });
        let task = SessionLogWriterTask {
            writer: Arc::clone(&writer),
            requests: receiver,
        };
        (writer, task)
    }

    #[must_use]
    pub fn readiness(&self) -> RecoveryReadinessGate {
        RecoveryReadinessGate {
            ready: self.ready.subscribe(),
        }
    }

    /// Closes every turn, item and approval wait left open by an earlier run, once, then opens
    /// the readiness gate. Run before any session owner attaches or any reader opens.
    pub async fn run_startup_recovery(
        &self,
    ) -> Result<SessionLogRepairReport, SessionLogStoreError> {
        let mut store = self.store.lock().await;
        let report = store.repair_open_work(self.now_ms()).await?;
        self.reader
            .get_or_try_init(|| switchboard_session_log::SessionLogReader::open(&store))
            .await?;
        self.ready.send_replace(true);
        Ok(report)
    }

    /// Whether this session's recording is keeping up. A new turn is admitted only while it is
    /// `Current` (R48); a running turn and a stop are never held by it.
    #[must_use]
    pub fn recording_health(&self, session: &SessionLogKey) -> RecordingHealth {
        if !*self.ready.borrow() {
            return RecordingHealth::Behind(RecordingBehindReason::Recovering);
        }
        self.health
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .of_session(session, self.clock.monotonic_now(), self.budget)
    }

    /// Counts `request`'s work as the session's unanswered work, then queues it. Counted
    /// first, so the writer can never answer work it has not yet counted; uncounted again if
    /// it never reached the queue.
    fn queue(&self, request: WriterRequest) -> Result<(), SessionLogCommitFailure> {
        self.health_state()
            .work_queued(request.session(), request.queued_at());
        self.queue_counted(request)
    }

    /// Queues `request`, whose work is already counted; uncounts it if it never reached the
    /// queue. From the queue on, the writer answers it.
    fn queue_counted(&self, request: WriterRequest) -> Result<(), SessionLogCommitFailure> {
        #[cfg(any(test, feature = "test-support"))]
        let mut count = self.queue_count();
        self.requests.send(request).map_err(|error| {
            let request = error.0;
            let mut health = self.health_state();
            health.work_answered(request.session(), request.queued_at());
            for &extra in request.extra_queued_at() {
                health.work_answered(request.session(), extra);
            }
            SessionLogCommitFailure::WriterStopped
        })?;
        #[cfg(any(test, feature = "test-support"))]
        {
            *count += 1;
        }
        Ok(())
    }

    #[cfg(any(test, feature = "test-support"))]
    fn queue_count(&self) -> std::sync::MutexGuard<'_, usize> {
        self.queued_requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Count requests submitted to a paused writer, excluding work reserved before submission.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn queued_requests_for_test(&self) -> usize {
        if self.is_closed() {
            0
        } else {
            *self.queue_count()
        }
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.requests.is_closed()
    }

    /// A queue receiver disappears on normal exit and on failure. Waiting for it
    /// must not keep the log or its SQLite connection alive.
    pub(crate) fn closed(&self) -> impl Future<Output = ()> + Send + 'static + use<> {
        let requests = self.requests.clone();
        async move { requests.closed().await }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn cap_file_pages_for_test(
        &self,
        max_pages: u32,
    ) -> Result<(), SessionLogStoreError> {
        self.store.lock().await.cap_file_pages(max_pages).await
    }

    /// Test support: every save handed to the writer is answered and no force is in flight.
    /// A test that steps the injected clock waits for this before a step, as real time would
    /// have let those saves finish; otherwise work queued before the step reads as having
    /// waited the whole step.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.health_state().is_idle()
    }

    fn health_state(&self) -> std::sync::MutexGuard<'_, HealthState> {
        self.health.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `session` may start a new turn now. The session's owner asks this in its
    /// serialized Prompt step, before any offer reaches the agent (R48, D41).
    #[must_use]
    pub fn admit_new_turn(&self, session: &SessionLogKey) -> NewTurnAdmission {
        self.recording_health(session).into()
    }

    /// Gives a session its log if it has none; idempotent.
    pub async fn ensure_session(
        &self,
        input: &SessionLogSessionInput,
    ) -> Result<SessionLogHead, SessionLogReadError> {
        self.check_ready()?;
        let head = self
            .store
            .lock()
            .await
            .ensure_session(input, self.now_ms())
            .await?;
        self.known_sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(input.session_key.clone(), head.history_id.clone());
        Ok(head)
    }

    #[must_use]
    pub fn knows_session(&self, session: &SessionLogKey) -> bool {
        self.known_sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(session)
    }

    /// Binds Central's registration to the session's header (D43).
    pub async fn bind_registration(
        &self,
        session: &SessionLogKey,
        central_session_id: &CentralSessionId,
        workspace_id: Option<&WorkspaceId>,
    ) -> Result<bool, SessionLogReadError> {
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
            .bind_registration(session, central_session_id, workspace_id, self.now_ms())
            .await?)
    }

    /// Queues events for the next forced group and waits for their confirmation.
    pub async fn commit_events(
        &self,
        session: SessionLogKey,
        ensure: Option<SessionLogSessionInput>,
        events: Vec<NewSessionLogEvent>,
    ) -> Result<SessionLogCommitted, SessionLogCommitFailure> {
        let receiver = self.submit_events(session, ensure, events)?;
        receiver
            .await
            .unwrap_or(Err(SessionLogCommitFailure::WriterStopped))
    }

    /// Queues events in the caller's order and returns the confirmation to await. Callers that
    /// must keep their batches in order submit synchronously and await later.
    pub fn submit_events(
        &self,
        session: SessionLogKey,
        ensure: Option<SessionLogSessionInput>,
        events: Vec<NewSessionLogEvent>,
    ) -> Result<
        oneshot::Receiver<Result<SessionLogCommitted, SessionLogCommitFailure>>,
        SessionLogCommitFailure,
    > {
        self.submit_events_with_registration(session, ensure, None, events)
    }

    /// [`Self::submit_events`], recording `registration` on the session's header in the same
    /// forced save as the events, after `ensure` has given the session its log (D43). A crash
    /// can then never leave saved events under a header without the workspace Central had
    /// already registered.
    pub fn submit_events_with_registration(
        &self,
        session: SessionLogKey,
        ensure: Option<SessionLogSessionInput>,
        registration: Option<SessionRegistrationBinding>,
        events: Vec<NewSessionLogEvent>,
    ) -> Result<
        oneshot::Receiver<Result<SessionLogCommitted, SessionLogCommitFailure>>,
        SessionLogCommitFailure,
    > {
        let (request, receiver) = events_request(
            session,
            ensure,
            registration,
            events,
            self.clock.monotonic_now(),
        );
        self.queue(request)?;
        Ok(receiver)
    }

    /// Queues one draft row for the next forced group. `oldest_change_at` is when the oldest
    /// text this row carries was taken, so its age counts toward the budget.
    pub async fn save_draft(
        &self,
        input: DraftRowInput,
        oldest_change_at: ClockInstant,
    ) -> Result<DraftSaved, DraftSaveFailure> {
        self.submit_draft(input, oldest_change_at)?
            .await
            .unwrap_or(Err(DraftSaveFailure::WriterStopped))
    }

    /// Queues one draft row and returns the answer to await, so several parts' rows ride one
    /// forced group.
    pub fn submit_draft(
        &self,
        input: DraftRowInput,
        oldest_change_at: ClockInstant,
    ) -> Result<oneshot::Receiver<Result<DraftSaved, DraftSaveFailure>>, DraftSaveFailure> {
        #[cfg(test)]
        if self
            .reject_next_draft
            .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            return Err(DraftSaveFailure::WriterStopped);
        }
        let (reply, receiver) = oneshot::channel();
        self.queue(WriterRequest::Draft {
            input,
            queued_at: oldest_change_at,
            reply,
        })
        .map_err(|_| DraftSaveFailure::WriterStopped)?;
        Ok(receiver)
    }

    /// The saved text so far of an open item's parts, as their journals rebuild it.
    pub async fn draft_texts(
        &self,
        session: &SessionLogKey,
        item_id: &switchboard_session_payloads::ItemId,
    ) -> Result<Vec<DraftText>, SessionLogReadError> {
        self.check_ready()?;
        Ok(self
            .store
            .lock()
            .await
            .draft_texts(session, item_id.as_str())
            .await?)
    }

    pub(crate) fn register_tool_waits(&self, key: &SessionLogKey, source: Arc<dyn ToolWaitSource>) {
        self.tool_waits
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.clone(), Arc::downgrade(&source));
    }

    fn tool_wait_source(&self, key: &SessionLogKey) -> Option<Arc<dyn ToolWaitSource>> {
        self.tool_waits
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .and_then(std::sync::Weak::upgrade)
    }

    /// Forces the log's record that an approval wait opened (R49): our private reference, its
    /// turn and the Router run, nothing else. Answers with the saved event's id only after
    /// the forced commit; an uncertain commit is matched by its exact event first.
    pub async fn force_wait_open(
        &self,
        session: SessionLogSessionInput,
        wait: ApprovalWaitRecord,
        router_run: String,
    ) -> Result<SessionLogEventId, SessionLogCommitFailure> {
        let event = NewSessionLogEvent {
            event_id: self.mint_event_id(),
            request_id: String::new(),
            payload: SessionLogEventPayload::ApprovalWaitOpened {
                private_ref: wait.private_ref,
                turn_id: wait.turn_id,
                item_id: wait.item_id,
            },
            context: SessionLogEventContext {
                router_run_id: Some(router_run),
                ..SessionLogEventContext::default()
            },
        };
        let event_id = event.event_id.clone();
        match self.tool_wait_source(&session.session_key) {
            Some(source) => source.submit_wait(self, session, event).await?,
            None => {
                self.commit_events(session.session_key.clone(), Some(session), vec![event])
                    .await?;
            }
        }
        Ok(event_id)
    }

    /// Records that a wait closed on this Mac, naming the same turn and item as its open; the
    /// log refuses a close that names others. Nothing saved is rewritten (R49).
    pub async fn record_wait_closed(
        &self,
        wait: ApprovalWaitRecord,
    ) -> Result<(), SessionLogCommitFailure> {
        self.check_ready()
            .map_err(|_| SessionLogCommitFailure::NotSaved(RecordingBehindReason::Recovering))?;
        let session = self
            .store
            .lock()
            .await
            .wait_session(&wait.private_ref)
            .await
            .map_err(|error| SessionLogCommitFailure::NotSaved(error.trouble().into()))?;
        let Some(session) = session else {
            return Ok(());
        };
        let event = self.new_event(SessionLogEventPayload::ApprovalWaitClosed {
            private_ref: wait.private_ref,
            turn_id: wait.turn_id,
            item_id: wait.item_id,
            local_state: switchboard_session_log::WaitCloseState::Closed,
        });
        self.commit_events(session, None, vec![event])
            .await
            .map(|_| ())
    }

    fn check_ready(&self) -> Result<(), SessionLogReadError> {
        if *self.ready.borrow() {
            Ok(())
        } else {
            Err(SessionLogReadError::Recovering)
        }
    }

    fn now_ms(&self) -> i64 {
        self.clock.utc_now().timestamp_millis()
    }

    /// A fresh event id, minted before the save so an uncertain commit can be matched (R48).
    #[must_use]
    pub fn mint_event_id(&self) -> SessionLogEventId {
        SessionLogEventId::mint(&self.ids, self.now_ms())
    }

    /// A new event with the empty M3 request id (R50) and no agent ids.
    #[must_use]
    pub fn new_event(&self, payload: SessionLogEventPayload) -> NewSessionLogEvent {
        NewSessionLogEvent {
            event_id: self.mint_event_id(),
            request_id: String::new(),
            payload,
            context: SessionLogEventContext::default(),
        }
    }

    #[must_use]
    pub fn clock(&self) -> &Arc<dyn RuntimeClock> {
        &self.clock
    }
}

/// What an approval wait's open and close records name (R49): our private reference, its turn
/// and its item. Never the offer, the answer, a callback, a secret or who may answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalWaitRecord {
    pub private_ref: String,
    pub turn_id: Option<switchboard_session_payloads::TurnId>,
    pub item_id: Option<switchboard_session_payloads::ItemId>,
}

/// A session's committed durable events after a number, through its newest saved number.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionLogDurableCut {
    pub history_id: SessionLogHistoryId,
    pub events_after: u64,
    pub durable_end: u64,
    pub events: Vec<StoredSessionLogEvent>,
}

impl SessionLogWriterTask {
    /// Forces one sealed group at a time until shutdown. Saves wait for startup repair.
    pub async fn run(mut self, shutdown: CancellationToken) {
        let mut readiness = self.writer.readiness();
        tokio::select! {
            biased;
            () = shutdown.cancelled() => return,
            () = readiness.wait_ready() => {}
        }
        let writer = Arc::clone(&self.writer);
        let mut full_delay = RetryDelay::default();
        loop {
            let first = tokio::select! {
                biased;
                () = shutdown.cancelled() => return,
                request = self.requests.recv() => match request {
                    Some(request) => request,
                    None => return,
                },
                () = recovery_probe_due(&writer, &mut full_delay) => {
                    probe_store(&writer).await;
                    continue;
                }
            };
            let mut group = vec![first];
            while group.len() < MAX_GROUP_MEMBERS {
                match self.requests.try_recv() {
                    Ok(request) => group.push(request),
                    Err(_) => break,
                }
            }
            #[cfg(any(test, feature = "test-support"))]
            {
                *writer.queue_count() -= group.len();
            }
            // A lasting event is saved ahead of drafts ready at the same moment.
            group.sort_by_key(|request| matches!(request, WriterRequest::Draft { .. }));
            self.force_group(group).await;
            full_delay = RetryDelay::default();
        }
    }
}

#[path = "session_log_group.rs"]
mod session_log_group;

/// A reservation can be released without another request reaching the writer.
/// Keep scheduling the wake while Full, but only probe the file when idle.
async fn recovery_probe_due(writer: &SessionLogWriter, full_delay: &mut RetryDelay) {
    let trouble = writer.health_state().store_trouble();
    match trouble {
        Some(RecordingBehindReason::Busy) => {
            writer.clock.sleep_for(BUSY_RECOVERY_PROBE_INTERVAL).await
        }
        Some(RecordingBehindReason::Full) => writer.clock.sleep_for(full_delay.next_pause()).await,
        _ => std::future::pending::<()>().await,
    }
}

/// Taking the lock lets an idle writer admit another attempt without creating a record.
async fn probe_store(writer: &SessionLogWriter) {
    if !writer.health_state().can_probe() {
        return;
    }
    let mut store = writer.store.lock().await;
    if !writer.health_state().can_probe() {
        return;
    }
    if store.probe_writable().await.is_ok() {
        let mut health = writer.health_state();
        let was_blocked = health.store_trouble().is_some();
        health.probe_succeeded();
        if was_blocked && health.store_trouble().is_none() {
            writer.recording_advanced(true, &[], &[]);
        }
    }
}

enum GroupFailure {
    NotSaved(SessionLogGroupError),
    /// The commit was uncertain; each events member that is found saved by its exact ids is
    /// answered as saved, and every other member is answered not saved.
    Reconciled {
        trouble: SessionLogTrouble,
        landed: Vec<Option<SessionLogMemberOutcome>>,
    },
}

async fn reconcile_uncertain(
    store: &mut SessionLogStore,
    group: &[WriterRequest],
    error: SessionLogStoreError,
    live: &session_log_live::SessionLogLive,
) -> GroupFailure {
    let trouble = error.trouble();
    let mut landed = Vec::with_capacity(group.len());
    for request in group {
        let WriterRequest::Events { events, .. } = request else {
            // A draft is never confirmed on an uncertain force; the next tick saves it again.
            landed.push(None);
            continue;
        };
        let lookup = find_commit(store, events).await;
        landed.push(live.reconcile_events(request, lookup));
    }
    GroupFailure::Reconciled { trouble, landed }
}

/// A save uses a single transaction, so a receipt requires the complete, ordered sequence.
async fn find_commit(
    store: &mut SessionLogStore,
    events: &[NewSessionLogEvent],
) -> Result<Option<SessionLogCommitted>, SessionLogStoreError> {
    let mut saved = Vec::with_capacity(events.len());
    let mut history = None;
    let mut previous: Option<u64> = None;
    for event in events {
        let Some((history_id, event_number)) = store.find_event(&event.event_id).await? else {
            return Ok(None);
        };
        if history.as_ref().is_some_and(|id| id != &history_id)
            || previous.is_some_and(|number| number.checked_add(1) != Some(event_number))
        {
            return Err(SessionLogStoreError::InvalidRow(
                "inconsistent event receipt",
            ));
        }
        previous = Some(event_number);
        history = Some(history_id);
        saved.push(SavedSessionLogEvent {
            event_id: event.event_id.clone(),
            event_number,
        });
    }
    Ok(history.map(|history_id| SessionLogCommitted {
        history_id,
        events: saved,
    }))
}

impl SessionLogWriter {
    /// Look up a retry by its original event ids. Unknown outcomes also owe
    /// live readers their events, in the same order as their durable numbers.
    pub(crate) async fn lookup_commit(
        &self,
        session: &SessionLogKey,
        events: &[NewSessionLogEvent],
    ) -> Result<Option<SessionLogCommitted>, SessionLogReadError> {
        self.check_ready()?;
        let mut store = self.store.lock().await;
        self.live.resolve_pending(&mut store, session).await?;
        Ok(find_commit(&mut store, events).await?)
    }
}

impl SessionLogWriter {
    /// Records how a group's force ended and that each of its requests is answered, before
    /// any answer is sent: a caller woken by its answer never reads its own work as waiting.
    fn record_health(
        &self,
        trouble: Option<RecordingBehindReason>,
        group: &[WriterRequest],
        outcomes: &[Option<SessionLogMemberOutcome>],
    ) {
        let mut health = self.health_state();
        let now = self.clock.monotonic_now();
        let was_blocked = health.store_trouble().is_some() || health.force_is_stalled(now);
        let cause = health.force_ended(trouble);
        for (index, request) in group.iter().enumerate() {
            let unresolved = outcomes.get(index).is_none_or(Option::is_none);
            for queued_at in std::iter::once(request.queued_at())
                .chain(request.extra_queued_at().iter().copied())
            {
                health.work_answered(request.session(), queued_at);
                if let Some(cause) = cause
                    && unresolved
                {
                    health.retry_cause(request.session(), queued_at, cause);
                }
            }
        }
        if trouble.is_none() {
            self.recording_advanced(
                was_blocked && health.store_trouble().is_none(),
                group,
                outcomes,
            );
        }
    }
}

fn answer(request: WriterRequest, outcome: SessionLogMemberOutcome) {
    match (request, outcome) {
        (
            WriterRequest::Events { reply, .. },
            SessionLogMemberOutcome::EventsSaved { history_id, events },
        ) => {
            let _caller_gone = reply.send(Ok(SessionLogCommitted { history_id, events }));
        }
        (WriterRequest::Events { reply, .. }, SessionLogMemberOutcome::EventsRefused(refusal)) => {
            let _caller_gone = reply.send(Err(SessionLogCommitFailure::Refused(refusal)));
        }
        (WriterRequest::Draft { reply, .. }, SessionLogMemberOutcome::DraftSaved(saved)) => {
            let _caller_gone = reply.send(Ok(saved));
        }
        (WriterRequest::Draft { reply, .. }, SessionLogMemberOutcome::DraftRefused(refusal)) => {
            let _caller_gone = reply.send(Err(DraftSaveFailure::Refused(refusal)));
        }
        (request, _mismatched) => fail(request, RecordingBehindReason::Unavailable),
    }
}

fn fail(request: WriterRequest, reason: RecordingBehindReason) {
    match request {
        WriterRequest::Events { reply, .. } => {
            let _caller_gone = reply.send(Err(SessionLogCommitFailure::NotSaved(reason)));
        }
        WriterRequest::Draft { reply, .. } => {
            let _caller_gone = reply.send(Err(DraftSaveFailure::NotSaved(reason)));
        }
    }
}

#[cfg(test)]
#[path = "session_log_writer_test.rs"]
mod tests;
