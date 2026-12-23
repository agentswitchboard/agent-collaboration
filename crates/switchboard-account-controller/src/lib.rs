//! Account selection, reservations and scoped exhaustion notifications.
#![deny(clippy::wildcard_enum_match_arm)]

mod controller;
mod exhaustion_episodes;
mod exhaustion_notice;
mod pool;
pub use exhaustion_notice::{
    RenderedExhaustionNotice, format_exhaustion_notice, format_human_exhaustion_refusal,
};
pub use switchboard_account_machines::{PrincipalHealth, SelectionError};

pub use controller::{AccountController, ControllerError, ReservationGuard};
pub use pool::{AccountAdapterRegistry, PoolRequest, RuntimeStatus};

#[cfg(test)]
mod controller_test;
mod exhaustion_dispatch;
pub use exhaustion_dispatch::{
    DelegateParent, ExhaustionDispatch, ExhaustionRoutes, LocalDelivery,
};
