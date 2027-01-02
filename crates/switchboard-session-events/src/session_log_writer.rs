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
    SessionLogIdMint, SessionLogKey, SessionLogMemberOutcome, SessionLogSessionInput,
    SessionLogStore, SessionLogStoreError, SessionLogTrouble, SessionRegistrationBinding,
    StoredSessionLogEvent,
};
use tokio::sync::{mpsc, oneshot, watch};
use workspace_ids::{CentralSessionId, WorkspaceId};

use crate::recording_health::{
    HealthState, NewTurnAdmission, RecordingBehindReason, RecordingBudget, RecordingHealth,
};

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

#[path = "writer_requests.rs"]
mod writer_requests;
use writer_requests::{
    EventsReceipt, WriterRequest, answer, coalesced_events_request, events_request, fail,
};
#[path = "startup_recovery.rs"]
mod startup_recovery;
pub use startup_recovery::RecoveryReadinessGate;
#[path = "approval_wait_records.rs"]
mod approval_wait_records;
pub use approval_wait_records::ApprovalWaitRecord;
#[path = "uncertain_commits.rs"]
mod uncertain_commits;
use uncertain_commits::{GroupFailure, find_commit, reconcile_uncertain};
#[path = "pending_save_work.rs"]
mod pending_save_work;
#[path = "writer_task.rs"]
mod writer_task;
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
    /// Sent whenever a session may have caught up; time alone never lets one catch up.
    may_be_current: watch::Sender<()>,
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
        tokio::spawn(task.run(tokio_util::sync::CancellationToken::new()));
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
            may_be_current: watch::channel(()).0,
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
            self.may_be_current.send_replace(());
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

    /// Record a registration without publishing an event or replacing an existing history.
    pub async fn ensure_registered_session(
        &self,
        input: &SessionLogSessionInput,
        binding: &SessionRegistrationBinding,
    ) -> Result<SessionLogHead, SessionLogReadError> {
        self.check_ready()?;
        let head = self
            .store
            .lock()
            .await
            .ensure_registered_session(input, binding, self.now_ms())
            .await?;
        self.known_sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(input.session_key.clone(), head.history_id.clone());
        Ok(head)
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

/// A session's committed durable events after a number, through its newest saved number.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionLogDurableCut {
    pub history_id: SessionLogHistoryId,
    pub events_after: u64,
    pub durable_end: u64,
    pub events: Vec<StoredSessionLogEvent>,
}

#[path = "session_log_group.rs"]
mod session_log_group;

/// Preserve the start of file trouble and the recovery wake across publication.
struct CompletedForce<'writer> {
    active: Option<&'writer SessionLogWriter>,
    started: ClockInstant,
}

impl Drop for CompletedForce<'_> {
    fn drop(&mut self) {
        if let Some(writer) = self.active.take() {
            writer.health_state().force_finished();
        }
    }
}

impl SessionLogWriter {
    /// Records how a group's force ended and that each of its requests is answered, before
    /// any answer is sent: a caller woken by its answer never reads its own work as waiting.
    fn record_health(
        &self,
        mut force: CompletedForce<'_>,
        trouble: Option<RecordingBehindReason>,
        group: &[WriterRequest],
        outcomes: &[Option<SessionLogMemberOutcome>],
    ) {
        let mut health = self.health_state();
        let was_blocked =
            health.store_trouble().is_some() || health.force_is_stalled(self.clock.monotonic_now());
        let cause = health.record_force_outcome(force.started, trouble);
        // Admission must see either the stalled force or its published failure.
        health.force_finished();
        force.active = None;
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
        self.may_be_current.send_replace(());
        if trouble.is_none() {
            self.recording_advanced(
                was_blocked && health.store_trouble().is_none(),
                group,
                outcomes,
            );
        }
    }
}

#[cfg(test)]
#[path = "session_log_writer_test.rs"]
mod tests;
