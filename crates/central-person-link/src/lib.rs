//! The authority and two-state lifetime of one admitted person connection.
#![forbid(unsafe_code)]

mod approval_leases;
#[path = "board/board_dispatch.rs"]
mod board_dispatch;
mod connection_lifetime;
mod connection_registry;
mod gateway_policy;
mod live_topics;
#[path = "board/person_board_call.rs"]
mod person_board_call;
mod person_dispatch;
mod person_frame;

pub use connection_lifetime::{PersonConnectionState, PersonRevision};
pub use connection_registry::{PersonConnectionRegistry, RegisteredPersonConnection};
pub use fleet_signin::person_proof::{PersonClientType, PersonSocketAttachment};
pub use live_topics::granted_live_topics;
pub use person_board_call::PersonBoardCall;
pub use person_dispatch::dispatch;
pub use person_frame::{PersonAutomationCall, PersonFrame};

/// The close reason for a frame central will not serve.
pub const UNSUPPORTED_PERSON_FRAME: &str = "unsupported person frame";

#[cfg(test)]
#[path = "dispatch_test.rs"]
mod dispatch_tests;
