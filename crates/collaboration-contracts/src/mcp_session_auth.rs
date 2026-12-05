//! Per-session Hop 1 MCP bearer authentication contracts.

use collaboration_protocol::{SessionId, SessionRef};

/// Identity established by the MCP HTTP authentication layer before a tool runs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum McpAuthenticatedCaller {
    /// Request presented a valid, bound Hop 1 bearer token for this exact session.
    Session(SessionRef),
    /// Request carried no Hop 1 bearer token.
    Unproven,
}

/// Verified live parent session allowed to invoke authenticated same-Mac
/// provider session creation.
///
/// Constructible only from a verified [`McpAuthenticatedCaller::Session`];
/// never deserializable from untrusted JSON DTOs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuthenticatedSessionCreator {
    session: SessionRef,
}

impl AuthenticatedSessionCreator {
    #[must_use]
    pub fn from_authenticated_caller(caller: &McpAuthenticatedCaller) -> Option<Self> {
        match caller {
            McpAuthenticatedCaller::Session(session) => Some(Self {
                session: session.clone(),
            }),
            McpAuthenticatedCaller::Unproven => None,
        }
    }

    #[must_use]
    pub fn session(&self) -> &SessionRef {
        &self.session
    }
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

    /// Returns `true` when `session_id` has an active bound Hop 1 bearer token and
    /// therefore MUST NOT be impersonated via bearerless HTTP calls.
    fn session_requires_bearer_token(&self, session_id: &SessionId) -> bool;
}
