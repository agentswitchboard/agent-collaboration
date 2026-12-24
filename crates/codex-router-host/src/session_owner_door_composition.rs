//! Start and address a session-owner task through the Host registry.

use collaboration_protocol::SessionRef;
use provider_session_machines::session_owner::{
    ConnectionEpoch, OwnerEvent, SessionOwnerRejection, SessionSnapshot,
};
use router_clock::RuntimeClock;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use switchboard_session_events::ProviderSessionEventHub;
use switchboard_session_store_contracts::SessionStore;

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::*;
#[path = "session_owner_panic_and_non_input_recovery_test.rs"]
mod panic_recovery;
#[path = "session_owner_door_retire_test.rs"]
mod retirement_tests;
#[path = "session_owner_door_test.rs"]
mod tests;
