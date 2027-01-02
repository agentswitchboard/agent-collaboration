//! Runs one person login refresh at a time, apart from the callers that wait for it.
//!
//! `coordinator_machine` decides; `coordinator_runtime` holds the state behind a
//! mutex, spawns the flight and runs the Keychain calls; `lock_free_loads` keeps count of the
//! loads that need no refresh; `refresh_telemetry` holds the closed names a refresh logs.

mod coordinator_machine;
mod coordinator_runtime;
mod lock_free_loads;
mod refresh_telemetry;

pub(crate) use coordinator_runtime::{
    FlightAdmission, FlightOutcome, KeychainStep, KeychainStepFailure, RefreshCoordinator,
    RefreshFlight,
};
pub(crate) use refresh_telemetry::{KeychainAction, RefreshFailure, log_successor_saved};
