//! Runs one person login refresh at a time, apart from the callers that wait for it.
//!
//! `coordinator_machine` decides; `coordinator_runtime` holds the state behind a
//! mutex, spawns the flight and runs its Keychain calls.

mod coordinator_machine;
mod coordinator_runtime;

pub(crate) use coordinator_runtime::{
    FlightAdmission, FlightOutcome, KeychainStep, KeychainStepFailure, RefreshCoordinator,
    RefreshFlight,
};
