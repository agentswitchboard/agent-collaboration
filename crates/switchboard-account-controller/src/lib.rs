//! Account selection, reservations and scoped exhaustion notifications.
#![deny(clippy::wildcard_enum_match_arm)]

mod controller;
mod exhaustion_episodes;
mod pool;

pub use controller::{AccountController, ControllerError, ReservationGuard};
pub use pool::{AccountAdapterRegistry, PoolRequest, RuntimeStatus};

#[cfg(test)]
mod controller_test;
