//! Account selection, reservations and scoped exhaustion notifications.
#![deny(clippy::wildcard_enum_match_arm)]

mod controller;
mod exhaustion_episodes;
mod exhaustion_notice;
mod pool;
mod session_reservation;
mod usage_reads;
pub use exhaustion_notice::{
    ExhaustionNoticeId, PinnedRefusal, RenderedExhaustionNotice, account_refusal,
    format_exhaustion_notice, format_human_exhaustion_refusal, format_selection_refusal,
    safe_label,
};
pub use switchboard_account_machines::{PrincipalHealth, SelectionError};

pub use controller::{AccountController, ControllerError, LocalProfileStatus};
pub use pool::{AccountAdapterRegistry, PoolRequest, RuntimeStatus};
pub use session_reservation::{PendingSessionReservation, ReservationGuard};
pub use usage_reads::UsageReadReason;
mod worker_pool;
pub use worker_pool::{
    CreateOnAccount, CreatePlacement, CreateTicket, ForkWork, LoadTicket, ManagedAccounts,
    ManagedWorkerPool, PlacedWork, SpawnFuture, StartedWorker, WorkAnswer, WorkLease, WorkerDoor,
    WorkerGone, WorkerPoolError, WorkerPoolFuture, WorkerSpawner, WorkerStopper,
};
mod worker_start_retries;
pub use worker_start_retries::{PAUSE_AFTER_EXIT, StartAttemptError, start_with_retries};

#[cfg(test)]
mod controller_test;
mod exhaustion_dispatch;
pub use exhaustion_dispatch::{
    DelegateParent, ExhaustionDispatch, ExhaustionRoutes, LocalDelivery,
};
