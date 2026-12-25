//! The session log's one writer (D32, D40, R47, R48).
//!
//! Every save goes through one task that owns the log's store. It takes whatever is waiting,
//! seals that as one group, and forces it in one transaction; whatever arrives meanwhile rides
//! the next group, so at most one force is in flight and no minimum gap is kept between forces.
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

/// How many requests one group may hold, so a group's work and bytes stay bounded; the rest
/// ride the next group in arrival order.
const MAX_GROUP_MEMBERS: usize = 256;
/// How many requests may wait for the writer before a new one is refused as behind.
const QUEUE_CAPACITY: usize = 4096;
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

/// Why events were not confirmed. Nothing is confirmed and no number is used.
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

/// Opens once startup repair has accounted for open work; until then every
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

/// Why a save of events never reached the writer's queue.
const fn events_not_queued(error: mpsc::error::TrySendError<()>) -> SessionLogCommitFailure {
    match error {
        mpsc::error::TrySendError::Full(()) => {
            SessionLogCommitFailure::NotSaved(RecordingBehindReason::Overdue)
        }
        mpsc::error::TrySendError::Closed(()) => SessionLogCommitFailure::WriterStopped,
    }
}

#[path = "pending_save_work.rs"]
mod pending_save_work;
pub(crate) use pending_save_work::PendingSaveWork;
#[path = "session_log_live.rs"]
mod session_log_live;
pub(crate) use session_log_live::LiveTextStep;
pub use session_log_live::{
    LivePartKind, LiveTextAddition, LiveTextRefusal, OpenPartText, SessionLiveChange,
    SessionLiveCut,
};
#[path = "session_log_commands.rs"]
mod session_log_commands;
#[path = "session_log_reads.rs"]
mod session_log_reads;

/// The one writer of the Router's session log, shared by every session owner and custody.
pub struct SessionLogWriter {
    requests: mpsc::Sender<WriterRequest>,
    store: Arc<tokio::sync::Mutex<SessionLogStore>>,
    clock: Arc<dyn RuntimeClock>,
    ready: watch::Sender<bool>,
    health: Mutex<HealthState>,
    budget: RecordingBudget,
    known_sessions: Mutex<BTreeMap<SessionLogKey, SessionLogHistoryId>>,
    ids: SessionLogIdMint,
    /// Saved events and live text, published in the order a reader joins (M20).
    live: session_log_live::SessionLogLive,
}

/// The writer's task; the composition root spawns it once.
pub struct SessionLogWriterTask {
    writer: Arc<SessionLogWriter>,
    requests: mpsc::Receiver<WriterRequest>,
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

    /// Test support: ends this writer as a stopped Router's ends. When this is the last handle
    /// to the writer, its task included, the log's connection is closed and the close waited
    /// for, so the next run's open never meets the old connection's closing checkpoint. A
    /// writer still held elsewhere is left open.
    ///
    /// # Errors
    ///
    /// The close's own failure.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn close_when_last(self: Arc<Self>) -> Result<(), SessionLogStoreError> {
        let Ok(writer) = Arc::try_unwrap(self) else {
            return Ok(());
        };
        let Ok(store) = Arc::try_unwrap(writer.store) else {
            return Ok(());
        };
        store.into_inner().close().await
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
        let (requests, receiver) = mpsc::channel(QUEUE_CAPACITY);
        let writer = Arc::new(Self {
            requests,
            store: Arc::new(tokio::sync::Mutex::new(store)),
            clock,
            ready: watch::channel(false).0,
            health: Mutex::default(),
            budget,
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

    /// Repairs readable work and records damage before opening
    /// the readiness gate. Run before any session owner attaches or any reader opens.
    pub async fn run_startup_recovery(
        &self,
    ) -> Result<SessionLogRepairReport, SessionLogStoreError> {
        let report = self
            .store
            .lock()
            .await
            .repair_open_work(self.now_ms())
            .await?;
        for piece in &report.unreadable {
            let session_id = piece
                .session
                .as_ref()
                .map(crate::recording_health::session_id)
                .unwrap_or("unidentified");
            tracing::warn!(
                target: "session_access",
                session_id, table = piece.table, row_id = piece.row_id.as_str(), reason = piece.reason,
                "session log repair skipped unreadable row"
            );
        }
        {
            let mut health = self.health_state();
            for session in &report.damaged_sessions {
                health.startup_failed_for(session);
            }
        }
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
    fn queue(&self, request: WriterRequest) -> Result<(), mpsc::error::TrySendError<()>> {
        self.health_state()
            .work_queued(request.session(), request.queued_at());
        self.queue_counted(request)
    }

    /// Queues `request`, whose work is already counted; uncounts it if it never reached the
    /// queue. From the queue on, the writer answers it.
    fn queue_counted(&self, request: WriterRequest) -> Result<(), mpsc::error::TrySendError<()>> {
        let (session, queued_at) = (request.session().clone(), request.queued_at());
        let extra_queued_at = request.extra_queued_at().to_vec();
        self.requests.try_send(request).map_err(|error| {
            let mut health = self.health_state();
            health.work_answered(&session, queued_at);
            for extra in extra_queued_at {
                health.work_answered(&session, extra);
            }
            match error {
                mpsc::error::TrySendError::Full(_) => mpsc::error::TrySendError::Full(()),
                mpsc::error::TrySendError::Closed(_) => mpsc::error::TrySendError::Closed(()),
            }
        })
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
        self.queue(request).map_err(events_not_queued)?;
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
        let (reply, receiver) = oneshot::channel();
        self.queue(WriterRequest::Draft {
            input,
            queued_at: oldest_change_at,
            reply,
        })
        .map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => {
                DraftSaveFailure::NotSaved(RecordingBehindReason::Overdue)
            }
            mpsc::error::TrySendError::Closed(_) => DraftSaveFailure::WriterStopped,
        })?;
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
        self.commit_events(session.session_key.clone(), Some(session), vec![event])
            .await?;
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
        loop {
            let first = tokio::select! {
                biased;
                () = shutdown.cancelled() => return,
                request = self.requests.recv() => match request {
                    Some(request) => request,
                    None => return,
                },
                () = busy_recovery_probe_due(&writer) => {
                    probe_busy_store(&writer).await;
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
            // A lasting event is saved ahead of drafts ready at the same moment.
            group.sort_by_key(|request| matches!(request, WriterRequest::Draft { .. }));
            self.force_group(group).await;
        }
    }

    async fn force_group(&self, group: Vec<WriterRequest>) {
        let writer = &self.writer;
        let started = writer.clock.monotonic_now();
        writer
            .health
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .force_started(started);
        let members = group
            .iter()
            .map(|request| match request {
                WriterRequest::Events {
                    session,
                    ensure,
                    registration,
                    events,
                    ..
                } => SessionLogGroupMember::EventsWithSetup {
                    session_key: session.clone(),
                    ensure: ensure.clone(),
                    registration: registration.clone(),
                    events: events.clone(),
                },
                WriterRequest::Draft { input, .. } => SessionLogGroupMember::Draft(input.clone()),
            })
            .collect::<Vec<_>>();
        let result = {
            let mut store = writer.store.lock().await;
            let mut attempts = 1;
            let result = loop {
                let result = store.commit_group(&members, writer.now_ms()).await;
                match result {
                    // A busy group rolled back whole; it is retried a bounded number of times
                    // before it is reported (A19). Nothing was numbered or confirmed meanwhile.
                    Err(SessionLogGroupError::NotSaved(ref error))
                        if error.trouble() == SessionLogTrouble::Busy
                            && attempts < BUSY_ATTEMPTS =>
                    {
                        attempts += 1;
                    }
                    result => break result,
                }
            };
            // Saved events reach the live stream before the store is released (M20).
            match result {
                Ok(outcomes) => {
                    let outcomes = outcomes.into_iter().map(Some).collect::<Vec<_>>();
                    writer.live.publish_saved(&group, &outcomes);
                    Ok(outcomes)
                }
                Err(SessionLogGroupError::Uncertain(error)) => {
                    let failure = reconcile_uncertain(&mut store, &group, error).await;
                    if let GroupFailure::Reconciled { landed, .. } = &failure {
                        writer.live.publish_saved(&group, landed);
                    }
                    Err(failure)
                }
                Err(error) => Err(GroupFailure::NotSaved(error)),
            }
        };
        match result {
            Ok(outcomes) => {
                writer.record_health(None, &group, &outcomes);
                for (request, outcome) in group.into_iter().zip(outcomes) {
                    match outcome {
                        Some(outcome) => answer(request, outcome),
                        None => fail(request, RecordingBehindReason::Unavailable),
                    }
                }
            }
            Err(GroupFailure::NotSaved(error)) => {
                let reason = RecordingBehindReason::from(error.store_error().trouble());
                writer.record_health(Some(reason), &group, &[]);
                for request in group {
                    fail(request, reason);
                }
            }
            Err(GroupFailure::Reconciled { trouble, landed }) => {
                let reason = RecordingBehindReason::from(trouble);
                writer.record_health(Some(reason), &group, &landed);
                for (request, outcome) in group.into_iter().zip(landed) {
                    match outcome {
                        Some(outcome) => answer(request, outcome),
                        None => fail(request, reason),
                    }
                }
            }
        }
    }
}

/// Resolves after one probe interval while recording is behind because the file was busy;
/// never otherwise.
async fn busy_recovery_probe_due(writer: &SessionLogWriter) {
    let busy = writer
        .health
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_busy();
    if busy {
        writer.clock.sleep_for(BUSY_RECOVERY_PROBE_INTERVAL).await;
    } else {
        std::future::pending::<()>().await;
    }
}

/// Clears a busy store's trouble once a save could take the lock again; nothing is written,
/// so no event, number or draft changes.
async fn probe_busy_store(writer: &SessionLogWriter) {
    let writable = writer.store.lock().await.probe_writable().await;
    if writable.is_ok() {
        writer
            .health
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .busy_cleared();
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
) -> GroupFailure {
    let trouble = error.trouble();
    let mut landed = Vec::with_capacity(group.len());
    for request in group {
        let WriterRequest::Events { events, .. } = request else {
            // A draft is never confirmed on an uncertain force; the next tick saves it again.
            landed.push(None);
            continue;
        };
        let mut saved = Vec::with_capacity(events.len());
        let mut history = None;
        for event in events {
            match store.find_event(&event.event_id).await {
                Ok(Some((history_id, event_number))) => {
                    history = Some(history_id);
                    saved.push(SavedSessionLogEvent {
                        event_id: event.event_id.clone(),
                        event_number,
                    });
                }
                Ok(None) | Err(_) => break,
            }
        }
        landed.push(match history {
            Some(history_id) if saved.len() == events.len() => {
                Some(SessionLogMemberOutcome::EventsSaved {
                    history_id,
                    events: saved,
                })
            }
            _ => None,
        });
    }
    GroupFailure::Reconciled { trouble, landed }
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
        health.force_ended(trouble);
        for (index, request) in group.iter().enumerate() {
            match outcomes.get(index).and_then(Option::as_ref) {
                Some(SessionLogMemberOutcome::MemberFailed { .. }) => {
                    health.session_damaged(request.session())
                }
                Some(SessionLogMemberOutcome::EventsSaved { events, .. }) if !events.is_empty() => {
                    health.events_saved(request.session())
                }
                _ => {}
            }
            health.work_answered(request.session(), request.queued_at());
            for &extra in request.extra_queued_at() {
                health.work_answered(request.session(), extra);
            }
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
        (request, SessionLogMemberOutcome::MemberFailed { reason }) => fail(request, reason.into()),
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
