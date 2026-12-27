//! Per-session Hop 1 MCP bearer authentication contracts.

use std::{future::Future, pin::Pin};

use collaboration_protocol::{SessionId, SessionRef};

/// Identity established by the MCP HTTP authentication layer before a tool runs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum McpAuthenticatedCaller {
    /// Request presented a valid, bound Hop 1 bearer token for this exact session, or named an
    /// interactive chat admitted on this Mac over a listener that believes such chats.
    Session(SessionRef),
    /// Request proved no session.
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
#[derive(Debug, PartialEq)]
pub enum McpTokenAuthOutcome {
    /// Token is bound and active for this exact session.
    Authenticated(SessionRef),
    /// Token is unknown, revoked, or malformed.
    Rejected,
    /// The token was minted for a creation that has not settled. The wait ends Authenticated
    /// when that creation binds it, or Rejected when it is revoked or the registry shuts down.
    AwaitingBind(BindWait),
}

/// The wait for a pending Hop 1 token's creation to settle.
///
/// It resolves to [`McpTokenAuthOutcome::Authenticated`] or [`McpTokenAuthOutcome::Rejected`],
/// never to another wait. It has no timer of its own: it ends when the token's creation binds
/// or revokes it, or when the caller drops it.
pub struct BindWait {
    bound_session: Pin<Box<dyn Future<Output = Option<SessionRef>> + Send>>,
}

impl BindWait {
    /// `bound_session` resolves to the session the token was bound to, or `None` when the
    /// token was revoked instead.
    #[must_use]
    pub fn new(bound_session: impl Future<Output = Option<SessionRef>> + Send + 'static) -> Self {
        Self {
            bound_session: Box::pin(bound_session),
        }
    }

    /// Waits for the token's creation to settle and answers how the token now authenticates.
    pub async fn settle(self) -> McpTokenAuthOutcome {
        match self.bound_session.await {
            Some(session) => McpTokenAuthOutcome::Authenticated(session),
            None => McpTokenAuthOutcome::Rejected,
        }
    }
}

impl std::fmt::Debug for BindWait {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("BindWait")
    }
}

/// Two waits are never equal: an unsettled wait has no outcome to compare yet.
impl PartialEq for BindWait {
    fn eq(&self, _other: &Self) -> bool {
        false
    }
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

    /// Returns `true` when `session_id` has an active bound Hop 1 bearer token or is marked by
    /// an admission, and therefore MUST NOT be named by a caller nobody has proven.
    fn session_requires_bearer_token(&self, session_id: &SessionId) -> bool;

    /// Begins one bearerless call naming `session_id`, or refuses it when the session
    /// requires a bearer token. The check and the start are one step, so a session marked
    /// bearer-required afterwards sees this call until it ends.
    fn begin_bearerless_call(
        &self,
        session_id: &SessionId,
    ) -> Result<BearerlessSessionCall, BearerRequired>;

    /// The interactive chat `session_id` names, if its admission on this Mac is complete. A
    /// listener for this Mac believes such a chat when it names itself, because its MCP client
    /// has no token to send. A session the Router launched is never answered.
    fn admitted_interactive_session(&self, session_id: &SessionId) -> Option<SessionRef>;

    /// Whether the Router launched the session `session_id` and gave it a token.
    fn is_router_launched(&self, session_id: &SessionId) -> bool;
}
