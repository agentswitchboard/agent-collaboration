//! Bounded write-side actor for proxy runtime SQLite mirror/proof writes.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use codex_router_core::ids::AccountId;
use codex_router_core::ids::ReservationId;
use codex_router_core::provider::Provider;
use codex_router_core::routes::RouteBand;
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::account_selection::RouteBandQueueDegradedReason;
use crate::account_selection::RouteBandQueueHealth;
use crate::account_selection::clear_route_band_queue_degraded_for_queue;
use crate::account_selection::mark_route_band_queue_degraded_for_queue;
use crate::account_selection::route_band_queue_health_key_prefix;
use crate::provider_error::ProviderErrorClassification;
use crate::telemetry::QueueDegradedEvent;
use crate::telemetry::QueueDegradedReason;
use crate::telemetry::QueueLagEvent;
use crate::telemetry::emit_db_write_queue_degraded;
use crate::telemetry::emit_db_write_queue_lag_observed;
use crate::telemetry::record_db_write_queue_depth;
use crate::telemetry::record_db_write_queue_event;
use codex_router_state::affinity_owner::PreviousResponseAffinityOwnerRecord;
use codex_router_state::session_account_affinity::SessionAccountAffinity;

mod session_affinity_scheduler;
mod write_repository;

use session_affinity_scheduler::{await_db_write_task_shutdown, run_session_affinity_scheduler};
#[cfg(test)]
pub(crate) use write_repository::QuotaWriteCompletion;
pub use write_repository::{DbWriteRepository, DbWriteRepositoryError, SqliteDbWriteRepository};

/// Default bounded capacity for durable provider exhaustion writes.
pub const PROVIDER_EXHAUSTION_QUEUE_CAPACITY: usize = 128;
const PROVIDER_EXHAUSTION_QUEUE_NAME: &str = "provider_quota_exhaustion";
const SESSION_ACCOUNT_AFFINITY_QUEUE_NAME: &str = "session_account_affinity";
const SESSION_ACCOUNT_AFFINITY_DEBOUNCE_SECONDS: u64 = 30;
const SESSION_ACCOUNT_AFFINITY_MAX_WAIT_SECONDS: u64 = 120;
const DB_WRITE_SHUTDOWN_DRAIN_GRACE_MS: u64 = 2_000;

/// Result of a non-blocking write actor enqueue attempt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DbWriteEnqueueResult {
    /// Command entered the bounded actor queue.
    Enqueued,
    /// Queue had no immediate capacity and the route band should be treated as degraded.
    FullDegraded,
    /// Actor was closed and the route band should be treated as degraded.
    ClosedDegraded,
}

/// Durable write command with only derived/scrubbed fields.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DbWriteCommand {
    /// Persist a derived provider quota exhaustion observation after runtime quarantine.
    ProviderQuotaExhausted {
        account_id: AccountId,
        route_band: RouteBand,
        classification: ProviderErrorClassification,
        observed_unix_seconds: u64,
    },
    /// Persist a previous-response affinity owner record.
    PreviousResponseAffinityOwner {
        owner: PreviousResponseAffinityOwnerRecord,
    },
    /// Persist the latest account selected for one Codex session.
    SessionAccountAffinity {
        route_band: RouteBand,
        affinity: SessionAccountAffinity,
    },
    /// Persist an active-client mirror acquisition.
    ActiveClientAcquired {
        route_band: RouteBand,
        process_run_id: String,
        reservation_id: ReservationId,
        account_id: AccountId,
        acquired_unix_seconds: u64,
        active_pressure: u32,
    },
    /// Persist an active-client mirror release.
    ActiveClientReleased {
        route_band: RouteBand,
        process_run_id: String,
        reservation_id: ReservationId,
        released_unix_seconds: u64,
    },
}

impl DbWriteCommand {
    /// Creates a derived provider quota exhaustion command.
    #[must_use]
    pub const fn provider_quota_exhausted(
        account_id: AccountId,
        route_band: RouteBand,
        classification: ProviderErrorClassification,
        observed_unix_seconds: u64,
    ) -> Self {
        Self::ProviderQuotaExhausted {
            account_id,
            route_band,
            classification,
            observed_unix_seconds,
        }
    }

    /// Creates a buffered previous-response affinity owner persistence command.
    #[must_use]
    pub const fn previous_response_affinity_owner(
        owner: PreviousResponseAffinityOwnerRecord,
    ) -> Self {
        Self::PreviousResponseAffinityOwner { owner }
    }

    /// Creates a buffered Codex session account-affinity command.
    #[must_use]
    pub const fn session_account_affinity(
        route_band: RouteBand,
        affinity: SessionAccountAffinity,
    ) -> Self {
        Self::SessionAccountAffinity {
            route_band,
            affinity,
        }
    }

    /// Creates a best-effort active-client mirror acquisition command.
    #[must_use]
    pub fn active_client_acquired(
        route_band: RouteBand,
        process_run_id: String,
        reservation_id: ReservationId,
        account_id: AccountId,
        acquired_unix_seconds: u64,
        active_pressure: u32,
    ) -> Self {
        Self::ActiveClientAcquired {
            route_band,
            process_run_id,
            reservation_id,
            account_id,
            acquired_unix_seconds,
            active_pressure,
        }
    }

    /// Creates a best-effort active-client mirror release command.
    #[must_use]
    pub fn active_client_released(
        route_band: RouteBand,
        process_run_id: String,
        reservation_id: ReservationId,
        released_unix_seconds: u64,
    ) -> Self {
        Self::ActiveClientReleased {
            route_band,
            process_run_id,
            reservation_id,
            released_unix_seconds,
        }
    }

    const fn routing_degraded_route_band(&self) -> Option<RouteBand> {
        match self {
            Self::ProviderQuotaExhausted { route_band, .. } => Some(*route_band),
            Self::PreviousResponseAffinityOwner { owner } => Some(owner.route_band()),
            Self::SessionAccountAffinity { .. } => None,
            Self::ActiveClientAcquired { .. } | Self::ActiveClientReleased { .. } => None,
        }
    }

    const fn route_band_label(&self) -> &'static str {
        match self {
            Self::ProviderQuotaExhausted { route_band, .. } => route_band.as_str(),
            Self::PreviousResponseAffinityOwner { owner } => owner.route_band().as_str(),
            Self::SessionAccountAffinity { route_band, .. } => route_band.as_str(),
            Self::ActiveClientAcquired { route_band, .. }
            | Self::ActiveClientReleased { route_band, .. } => route_band.as_str(),
        }
    }

    const fn observed_unix_seconds(&self) -> u64 {
        match self {
            Self::ProviderQuotaExhausted {
                observed_unix_seconds,
                ..
            } => *observed_unix_seconds,
            Self::PreviousResponseAffinityOwner { owner } => owner.created_unix_seconds(),
            Self::SessionAccountAffinity { affinity, .. } => affinity.last_seen_unix_seconds(),
            Self::ActiveClientAcquired {
                acquired_unix_seconds,
                ..
            } => *acquired_unix_seconds,
            Self::ActiveClientReleased {
                released_unix_seconds,
                ..
            } => *released_unix_seconds,
        }
    }

    const fn queue_name(&self) -> &'static str {
        match self {
            Self::ProviderQuotaExhausted { .. } => PROVIDER_EXHAUSTION_QUEUE_NAME,
            Self::PreviousResponseAffinityOwner { .. } => "affinity_owner",
            Self::SessionAccountAffinity { .. } => SESSION_ACCOUNT_AFFINITY_QUEUE_NAME,
            Self::ActiveClientAcquired { .. } | Self::ActiveClientReleased { .. } => {
                "active_client_mirror"
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct QueuedDbWriteCommand {
    command: DbWriteCommand,
    enqueued_at: Instant,
}

#[derive(Debug)]
enum DbWriteQueueItem {
    Write(QueuedDbWriteCommand),
    #[cfg(test)]
    QuotaBarrier(tokio::sync::oneshot::Sender<()>),
}

impl DbWriteQueueItem {
    fn into_write(self) -> Option<QueuedDbWriteCommand> {
        match self {
            Self::Write(command) => Some(command),
            #[cfg(test)]
            Self::QuotaBarrier(acknowledge) => {
                let _receiver_closed = acknowledge.send(());
                None
            }
        }
    }
}

/// Bounded write-side actor handle.
#[derive(Clone, Debug)]
pub struct DbWriteActor {
    provider_exhaustion_sender: mpsc::Sender<DbWriteQueueItem>,
    affinity_owner_sender: mpsc::Sender<DbWriteQueueItem>,
    session_affinity_sender: mpsc::Sender<DbWriteQueueItem>,
    active_mirror_sender: mpsc::Sender<DbWriteQueueItem>,
    shutdown: CancellationToken,
    closed: Arc<AtomicBool>,
    route_band_queue_health: RouteBandQueueHealth,
    last_degraded_event: Arc<Mutex<Option<QueueDegradedEvent>>>,
    last_queue_lag_event: Arc<Mutex<Option<QueueLagEvent>>>,
    task: Arc<Mutex<Option<JoinHandle<()>>>>,
    session_affinity_task: Arc<Mutex<Option<JoinHandle<()>>>>,
}

struct DbWriteActorRuntime {
    repository: Arc<dyn DbWriteRepository>,
    provider_exhaustion_receiver: mpsc::Receiver<DbWriteQueueItem>,
    affinity_owner_receiver: mpsc::Receiver<DbWriteQueueItem>,
    active_mirror_receiver: mpsc::Receiver<DbWriteQueueItem>,
    shutdown: CancellationToken,
    closed: Arc<AtomicBool>,
    route_band_queue_health: RouteBandQueueHealth,
    low_water_depth: usize,
    last_queue_lag_event: Arc<Mutex<Option<QueueLagEvent>>>,
}

#[derive(Clone, Debug)]
struct ScheduledSessionAffinity {
    account_id: Option<AccountId>,
    pending_command: Option<QueuedDbWriteCommand>,
    first_pending_at: Option<Instant>,
    latest_requested_at: Instant,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct SessionAffinityScheduleKey {
    provider: Provider,
    session_id: String,
}

impl ScheduledSessionAffinity {
    fn next_deadline(&self) -> Instant {
        let inactivity_deadline = self.latest_requested_at
            + std::time::Duration::from_secs(SESSION_ACCOUNT_AFFINITY_MAX_WAIT_SECONDS);
        let Some(first_pending_at) = self.first_pending_at else {
            return inactivity_deadline;
        };
        let debounce_deadline = self.latest_requested_at
            + std::time::Duration::from_secs(SESSION_ACCOUNT_AFFINITY_DEBOUNCE_SECONDS);
        let maximum_wait_deadline = first_pending_at
            + std::time::Duration::from_secs(SESSION_ACCOUNT_AFFINITY_MAX_WAIT_SECONDS);
        debounce_deadline.min(maximum_wait_deadline)
    }
}

impl DbWriteActor {
    /// Starts a bounded write actor on the current Tokio runtime.
    #[must_use]
    pub fn start(repository: Arc<dyn DbWriteRepository>, capacity: usize) -> Self {
        Self::start_on_handle(
            &Handle::current(),
            repository,
            RouteBandQueueHealth::default(),
            capacity,
        )
    }

    /// Starts a bounded write actor on an explicit Tokio runtime handle.
    #[must_use]
    pub fn start_on_handle(
        runtime_handle: &Handle,
        repository: Arc<dyn DbWriteRepository>,
        route_band_queue_health: RouteBandQueueHealth,
        capacity: usize,
    ) -> Self {
        let (provider_exhaustion_sender, provider_exhaustion_receiver) = mpsc::channel(capacity);
        let (affinity_owner_sender, affinity_owner_receiver) = mpsc::channel(capacity);
        let (session_affinity_sender, session_affinity_receiver) = mpsc::channel(capacity);
        let (active_mirror_sender, active_mirror_receiver) = mpsc::channel(capacity);
        let shutdown = CancellationToken::new();
        let closed = Arc::new(AtomicBool::new(false));
        let task_shutdown = shutdown.clone();
        let task_closed = Arc::clone(&closed);
        let task_route_band_queue_health = Arc::clone(&route_band_queue_health);
        let last_queue_lag_event = Arc::new(Mutex::new(None));
        let task_last_queue_lag_event = Arc::clone(&last_queue_lag_event);
        let session_repository = Arc::clone(&repository);
        let session_shutdown = shutdown.clone();
        let session_last_queue_lag_event = Arc::clone(&last_queue_lag_event);
        let low_water_depth = capacity / 4;
        let session_affinity_task = runtime_handle.spawn(async move {
            run_session_affinity_scheduler(
                session_repository,
                session_affinity_receiver,
                session_shutdown,
                capacity,
                session_last_queue_lag_event,
            )
            .await;
        });
        let task = runtime_handle.spawn(async move {
            run_db_write_actor(DbWriteActorRuntime {
                repository,
                provider_exhaustion_receiver,
                affinity_owner_receiver,
                active_mirror_receiver,
                shutdown: task_shutdown,
                closed: task_closed,
                route_band_queue_health: task_route_band_queue_health,
                low_water_depth,
                last_queue_lag_event: task_last_queue_lag_event,
            })
            .await;
        });
        Self {
            provider_exhaustion_sender,
            affinity_owner_sender,
            session_affinity_sender,
            active_mirror_sender,
            shutdown,
            closed,
            route_band_queue_health,
            last_degraded_event: Arc::new(Mutex::new(None)),
            last_queue_lag_event,
            task: Arc::new(Mutex::new(Some(task))),
            session_affinity_task: Arc::new(Mutex::new(Some(session_affinity_task))),
        }
    }

    /// Attempts to enqueue without awaiting queue capacity.
    #[must_use]
    pub fn try_enqueue(&self, command: DbWriteCommand) -> DbWriteEnqueueResult {
        self.try_enqueue_immediately(command)
    }

    fn try_enqueue_immediately(&self, command: DbWriteCommand) -> DbWriteEnqueueResult {
        if self.closed.load(Ordering::Acquire) {
            self.record_degraded_event(&command, QueueDegradedReason::Closed);
            return DbWriteEnqueueResult::ClosedDegraded;
        }
        let command_queue_name = command.queue_name();
        let command_route_band_label = command.route_band_label();
        let sender = self.sender_for_command(&command);
        let enqueued_at = Instant::now();
        match sender.try_reserve() {
            Ok(permit) => {
                permit.send(DbWriteQueueItem::Write(QueuedDbWriteCommand {
                    command,
                    enqueued_at,
                }));
                record_db_write_queue_event(
                    command_queue_name,
                    command_route_band_label,
                    "enqueued",
                    "none",
                );
                self.record_queue_depth(command_queue_name, command_route_band_label);
                DbWriteEnqueueResult::Enqueued
            }
            Err(mpsc::error::TrySendError::Full(())) => {
                self.record_degraded_event(&command, QueueDegradedReason::Full);
                DbWriteEnqueueResult::FullDegraded
            }
            Err(mpsc::error::TrySendError::Closed(())) => {
                if command.routing_degraded_route_band().is_some() {
                    self.closed.store(true, Ordering::Release);
                }
                self.record_degraded_event(&command, QueueDegradedReason::Closed);
                DbWriteEnqueueResult::ClosedDegraded
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn quota_barrier_for_test(&self) -> tokio::sync::oneshot::Receiver<()> {
        let (acknowledge, reached) = tokio::sync::oneshot::channel();
        // The HTTP response follows enqueue. This item follows those writes in the same FIFO.
        self.provider_exhaustion_sender
            .try_send(DbWriteQueueItem::QuotaBarrier(acknowledge))
            .expect("quota writer should accept a test barrier");
        reached
    }

    /// Returns the last scrubbed degraded queue event observed by this actor.
    #[must_use]
    pub fn last_degraded_event(&self) -> Option<QueueDegradedEvent> {
        match self.last_degraded_event.lock() {
            Ok(last_degraded_event) => last_degraded_event.clone(),
            Err(error) => {
                tracing::warn!(
                    error.class = "db_write_actor_degraded_event_lock_poisoned",
                    error.message = %error,
                    "codex_router.db_write_actor_degraded_event_unavailable"
                );
                None
            }
        }
    }

    /// Returns the last scrubbed queue-lag event observed by this actor.
    #[must_use]
    pub fn last_queue_lag_event(&self) -> Option<QueueLagEvent> {
        match self.last_queue_lag_event.lock() {
            Ok(last_queue_lag_event) => last_queue_lag_event.clone(),
            Err(error) => {
                tracing::warn!(
                    error.class = "db_write_actor_queue_lag_event_lock_poisoned",
                    error.message = %error,
                    "codex_router.db_write_actor_queue_lag_event_unavailable"
                );
                None
            }
        }
    }

    /// Cancels the actor and waits for the task to finish.
    pub async fn shutdown(&self) {
        self.drain(DB_WRITE_SHUTDOWN_DRAIN_GRACE_MS, async |grace, task| {
            tokio::time::timeout(grace, task).await.is_ok()
        })
        .await;
    }

    async fn drain(
        &self,
        grace_ms: u64,
        join: impl AsyncFn(std::time::Duration, &mut JoinHandle<()>) -> bool,
    ) {
        self.closed.store(true, Ordering::Release);
        self.shutdown.cancel();
        let task = match self.task.lock() {
            Ok(mut task) => task.take(),
            Err(error) => {
                tracing::warn!(
                    error.class = "db_write_actor_task_lock_poisoned",
                    error.message = %error,
                    "codex_router.db_write_actor_shutdown_task_unavailable"
                );
                None
            }
        };
        let session_affinity_task = match self.session_affinity_task.lock() {
            Ok(mut task) => task.take(),
            Err(error) => {
                tracing::warn!(
                    error.class = "session_affinity_task_lock_poisoned",
                    error.message = %error,
                    "codex_router.session_affinity_task_unavailable"
                );
                None
            }
        };
        tokio::join!(
            await_db_write_task_shutdown(task, grace_ms, &join),
            await_db_write_task_shutdown(session_affinity_task, grace_ms, &join),
        );
    }

    fn record_queue_depth(&self, queue_name: &'static str, route_band_label: &'static str) {
        let sender = self.sender_for_queue_name(queue_name);
        let depth = sender.max_capacity().saturating_sub(sender.capacity());
        record_db_write_queue_depth(queue_name, route_band_label, depth as u64);
    }

    fn record_degraded_event(&self, command: &DbWriteCommand, reason: QueueDegradedReason) {
        let route_band_degraded_reason = match reason {
            QueueDegradedReason::Full => RouteBandQueueDegradedReason::DbWriteQueueFull,
            QueueDegradedReason::Closed => RouteBandQueueDegradedReason::DbWriteQueueClosed,
            QueueDegradedReason::WriteFailed => RouteBandQueueDegradedReason::DbWriteFailed,
        };
        if let Some(route_band) = command.routing_degraded_route_band() {
            let _mark_result = mark_route_band_queue_degraded_for_queue(
                &self.route_band_queue_health,
                route_band,
                command.queue_name(),
                route_band_degraded_reason,
                command.observed_unix_seconds(),
            );
        }
        let event = emit_db_write_queue_degraded(
            command.queue_name(),
            command.route_band_label(),
            reason,
            self.sender_for_command(command).max_capacity(),
        );
        match self.last_degraded_event.lock() {
            Ok(mut last_degraded_event) => {
                *last_degraded_event = Some(event);
            }
            Err(error) => {
                tracing::warn!(
                    error.class = "db_write_actor_degraded_event_lock_poisoned",
                    error.message = %error,
                    "codex_router.db_write_actor_degraded_event_dropped"
                );
            }
        }
    }

    fn sender_for_command(&self, command: &DbWriteCommand) -> &mpsc::Sender<DbWriteQueueItem> {
        match command {
            DbWriteCommand::ProviderQuotaExhausted { .. } => &self.provider_exhaustion_sender,
            DbWriteCommand::PreviousResponseAffinityOwner { .. } => &self.affinity_owner_sender,
            DbWriteCommand::SessionAccountAffinity { .. } => &self.session_affinity_sender,
            DbWriteCommand::ActiveClientAcquired { .. }
            | DbWriteCommand::ActiveClientReleased { .. } => &self.active_mirror_sender,
        }
    }

    fn sender_for_queue_name(&self, queue_name: &str) -> &mpsc::Sender<DbWriteQueueItem> {
        match queue_name {
            PROVIDER_EXHAUSTION_QUEUE_NAME => &self.provider_exhaustion_sender,
            "affinity_owner" => &self.affinity_owner_sender,
            SESSION_ACCOUNT_AFFINITY_QUEUE_NAME => &self.session_affinity_sender,
            _ => &self.active_mirror_sender,
        }
    }
}

mod queue_worker;
#[cfg(test)]
use queue_worker::DbWriteCommandResult;
use queue_worker::{
    apply_db_write_command_result, handle_db_write_command, queue_lag_millis_since,
    run_db_write_actor,
};

#[cfg(test)]
#[path = "db_write_actor/test_support.rs"]
mod test_support;

#[cfg(test)]
#[path = "db_write_actor/queue_tests.rs"]
mod queue_tests;

#[cfg(test)]
#[path = "db_write_actor/session_affinity_tests.rs"]
mod session_affinity_tests;
