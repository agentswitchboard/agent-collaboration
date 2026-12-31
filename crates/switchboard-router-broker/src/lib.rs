#![forbid(unsafe_code)]

pub mod authority_projection;
mod broker_sockets;
mod broker_stream;
pub mod broker_transport;
pub mod broker_wire;
pub mod daemon_mcp_listener;
pub mod daemon_peer_registry;
#[cfg(all(unix, debug_assertions))]
mod debug_file_credential;
pub mod local_enrollment;
mod peer_authentication;
mod peer_pop;
pub mod person_mint;
mod rate_limiter;
pub mod session_binding;

pub use broker_sockets::{
    LoginReadyMarkerOutcome, PERSON_LOGIN_READY_FILENAME, write_person_login_ready,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BrokerRole {
    Gateway,
    Daemon,
    RouterBroker,
}
pub const MAX_BROKER_CONTROL_FRAME_BYTES: usize = 65_536;
pub const MAX_BROKER_FEED_FRAME_BYTES: usize = 262_144;
