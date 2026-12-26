//! A session reaches its workspace's shared MCP servers through this relay.
//!
//! The agent program speaks to the Router's own endpoint with its session bearer. The relay
//! finds the session's registration, asks sign-in for a token of that session, and speaks to
//! the Portal. It never reads what a tool is or answers, and the program never holds the token.

mod agent_answers;
mod connector_portal;
mod connector_relay;
mod connector_session;
mod enrolled_mac;
mod https_connector_portal;
mod outbound_https;
mod portal_address;
mod portal_reply;
mod program_request;
mod session_token;
mod sign_in_session_tokens;
mod token_cache;
mod token_request_queue;
mod tool_catalog;

#[cfg(test)]
mod relay_test_fixture;

pub use connector_portal::{
    ConnectorPortal, PortalAnswer, PortalExchange, PortalRequest, ProgressSink,
};
pub use connector_relay::{CallingSession, ConnectorRelay, ConnectorRelayPorts, RelayedMessages};
pub use connector_session::{
    ConnectorSession, ConnectorSessions, SessionChanges, SessionUnavailable,
};
pub use enrolled_mac::EnrolledMac;
pub use https_connector_portal::HttpsConnectorPortal;
pub use outbound_https::OutboundClientError;
pub use program_request::{ConnectorMethod, ProgramRequest};
pub use session_token::{
    MachineAccess, MachineAccessTokens, MintedToken, SessionConnectorTokens, SignInRefusal,
    TokenText,
};
pub use sign_in_session_tokens::HttpsSessionConnectorTokens;
