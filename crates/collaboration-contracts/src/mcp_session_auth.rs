//! Per-session Hop 1 MCP bearer authentication contracts.

use collaboration_protocol::SessionRef;

/// Identity established by the MCP HTTP authentication layer before a tool runs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum McpAuthenticatedCaller {
    /// Request presented a valid, bound Hop 1 bearer token for this exact session.
    Session(SessionRef),
    /// Request carried no Hop 1 bearer token.
    Unproven,
}

/// Result of authenticating one Hop 1 MCP bearer token.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum McpTokenAuthOutcome {
    /// Token is bound and active for this exact session.
    Authenticated(SessionRef),
    /// Token is unknown, pending bind, revoked, or malformed.
    Rejected,
}

/// Verifies per-session Hop 1 MCP bearer tokens on incoming HTTP MCP requests.
pub trait SessionMcpTokenAuthenticator: Send + Sync {
    fn authenticate(&self, bearer_token: &str) -> McpTokenAuthOutcome;
}
