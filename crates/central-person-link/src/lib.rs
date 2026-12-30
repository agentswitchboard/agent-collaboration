//! The authority and two-state lifetime of one admitted person connection.
#![forbid(unsafe_code)]

mod board_dispatch;
mod connection_lifetime;
mod connection_registry;
mod gateway_policy;
mod person_board_call;
mod person_dispatch;
mod person_frame;

use central_link_protocol::{LiveTopic, LiveTopicSet};
pub use connection_lifetime::{PersonConnectionState, PersonRevision};
pub use connection_registry::{PersonConnectionRegistry, RegisteredPersonConnection};
use fleet_signin::FleetPermission;
pub use fleet_signin::person_proof::{PersonClientType, PersonSocketAttachment};
pub use person_board_call::PersonBoardCall;
pub use person_dispatch::dispatch;
pub use person_frame::{PersonAutomationCall, PersonFrame};

pub fn granted_live_topics(
    connection: &PersonSocketAttachment,
    topics: Vec<LiveTopic>,
) -> LiveTopicSet {
    topics
        .into_iter()
        .filter(|topic| {
            connection.client_type() == PersonClientType::Web
                && match topic {
                    LiveTopic::Approvals => connection.client_type().allows_approval(),
                    LiveTopic::Machines => connection.permits(FleetPermission::ViewOrganization),
                }
        })
        .collect()
}

/// The close reason for a frame central will not serve.
pub const UNSUPPORTED_PERSON_FRAME: &str = "unsupported person frame";

#[cfg(test)]
#[path = "dispatch_test.rs"]
mod dispatch_tests;
