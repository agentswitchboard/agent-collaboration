//! Account selection, reservations and scoped exhaustion notifications.
#![deny(clippy::wildcard_enum_match_arm)]

mod controller;
mod exhaustion_episodes;
mod exhaustion_notice;
mod pool;
mod session_reservation;
pub use exhaustion_notice::{
    PinnedRefusal, RenderedExhaustionNotice, account_refusal, format_exhaustion_notice,
    format_human_exhaustion_refusal, format_selection_refusal,
};
pub use switchboard_account_machines::{PrincipalHealth, SelectionError};

pub use controller::{AccountController, ControllerError};
pub use pool::{AccountAdapterRegistry, PoolRequest, RuntimeStatus};
pub use session_reservation::{PendingSessionReservation, ReservationGuard};

#[cfg(test)]
mod controller_test;
mod exhaustion_dispatch;
pub use exhaustion_dispatch::{
    DelegateParent, ExhaustionDispatch, ExhaustionRoutes, LocalDelivery,
};
