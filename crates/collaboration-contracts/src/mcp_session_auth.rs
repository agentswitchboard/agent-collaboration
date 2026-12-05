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

/// A bearerless call naming a session that did not require a Hop 1 bearer token when the
/// call began. It is held for the call's whole run, and a session being admitted waits
/// until every such call naming it has ended before its credential can prove anything: a
/// call that passed the bearer check before admission must never act on the credential
/// admission commits.
pub struct BearerlessSessionCall {
    _held: Box<dyn Send + Sync>,
}

impl BearerlessSessionCall {
    /// `held` ends the call when it is dropped.
    #[must_use]
    pub fn new(held: impl Send + Sync + 'static) -> Self {
        Self {
            _held: Box::new(held),
        }
    }
}

impl std::fmt::Debug for BearerlessSessionCall {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("BearerlessSessionCall")
    }
}

/// The named session requires a Hop 1 bearer token; a bearerless call naming it is refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BearerRequired;

/// Verifies per-session Hop 1 MCP bearer tokens on incoming HTTP MCP requests.
pub trait SessionMcpTokenAuthenticator: Send + Sync {
    fn authenticate(&self, bearer_token: &str) -> McpTokenAuthOutcome;

    /// Returns `true` when `session_id` has an active bound Hop 1 bearer token, or is an
    /// admitted session, and therefore MUST NOT be impersonated via bearerless HTTP calls.
    fn session_requires_bearer_token(&self, session_id: &SessionId) -> bool;

    /// Begins one bearerless call naming `session_id`, or refuses it when the session
    /// requires a bearer token. The check and the start are one step, so a session marked
    /// bearer-required afterwards sees this call until it ends.
    fn begin_bearerless_call(
        &self,
        session_id: &SessionId,
    ) -> Result<BearerlessSessionCall, BearerRequired>;
}
