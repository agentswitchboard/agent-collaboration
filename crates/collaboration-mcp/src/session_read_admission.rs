//! Who a collaboration API request is (`mac-cutover/DEL-15`; `pq-cryptography/R3`, `R10`).
//!
//! One `Authorization` header names one credential. A Hop 1 `Bearer` token is an agent session
//! and keeps the agent tools. The two read credentials reach only the session read tools:
//!
//! - `SwitchboardTicket <token>` alone: a person's workspace capability ticket, checked offline
//!   against the ticket authority feed (ML-DSA-65 and every fence). An encoded token over
//!   16,384 bytes is refused before it is decoded or its signature checked.
//! - `LocalOwner <lop1 token>` alone: this Mac's owner, for sessions bound to no workspace.
//! - `SwitchboardTicket <token>` with `X-Switchboard-Local-Owner-Proof: <lop1 token>`: the owner
//!   with their own ticket; the ticket's person must be the proof's enrolled owner.
//!
//! A read credential that fails any check is not an HTTP error: every read it asks for gets the
//! one refusal, so a refused caller learns nothing, and a ticket the authority cannot check now
//! is unavailable rather than refused.

use std::sync::{Arc, OnceLock};

use axum::http::HeaderMap;
use collaboration_contracts::{
    BindWait, McpAuthenticatedCaller, McpTokenAuthOutcome, SessionMcpTokenAuthenticator,
};
use collaboration_protocol::SessionRef;
use router_clock::RuntimeClock;
use switchboard_session_ports::VerifiedReadPrincipal;
use switchboard_ticket_authority::{
    FeedBinding, LocalOwnerProofVerifier, MacMlDsa65Verifier, TicketAdmissionRefusal,
    TicketAuthorityGate,
};
use tokio::sync::Mutex;
use workspace_capability_ticket::MAX_SWITCHBOARD_TICKET_BYTES;
use workspace_ids::MachineId;

const BEARER_SCHEME: &str = "Bearer ";
const SWITCHBOARD_TICKET_SCHEME: &str = "SwitchboardTicket ";
const LOCAL_OWNER_SCHEME: &str = "LocalOwner ";
/// The header that carries the owner's proof beside their workspace ticket.
pub const LOCAL_OWNER_PROOF_HEADER: &str = "x-switchboard-local-owner-proof";

/// What the session endpoint checks read credentials against, from the Router's assembly.
#[derive(Clone)]
pub struct SessionReadAdmission {
    ticket_authority: Arc<TicketAuthorityGate>,
    feed_binding: FeedBinding,
    local_owner_proofs: LocalOwnerProofVerifier,
    /// The enrolled machine this Router reads for: a local owner proof must name it.
    machine_id: MachineId,
    clock: Arc<dyn RuntimeClock>,
}

impl SessionReadAdmission {
    #[must_use]
    pub fn new(
        ticket_authority: Arc<TicketAuthorityGate>,
        feed_binding: FeedBinding,
        local_owner_proofs: LocalOwnerProofVerifier,
        machine_id: MachineId,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            ticket_authority,
            feed_binding,
            local_owner_proofs,
            machine_id,
            clock,
        }
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.clock.utc_now().timestamp_millis()).unwrap_or(0)
    }
}

/// A read credential, checked.
#[derive(Clone, Debug)]
pub(crate) enum ReadCaller {
    /// A person's workspace ticket alone: reads, and the load query, in its workspaces.
    PersonReadTicket(VerifiedReadPrincipal),
    /// The local owner alone: reads and loads of sessions bound to no workspace.
    LocalOwnerOnly(VerifiedReadPrincipal),
    /// The local owner with their own ticket: reads and loads in both reaches.
    LocalOwnerWithWorkspaceTicket(VerifiedReadPrincipal),
    /// Presented but not admitted; every read is the one refusal.
    Refused,
    /// A ticket the authority could not check now; reads are unavailable, not refused.
    AuthorityUnavailable,
}

/// Who a request is, as the HTTP layer verified it.
#[derive(Clone, Debug)]
pub(crate) enum VerifiedHttpCaller {
    /// No credential, or a verified Hop 1 agent session: the agent tools.
    Agent(McpAuthenticatedCaller),
    /// A Hop 1 bearer awaiting a session ID. Discovery can proceed while tool calls wait.
    PendingAgent(PendingHttpAgent),
    /// A read credential: the session read tools only.
    Reader(ReadCaller),
}

/// One HTTP request's pending bearer. Clones share the settlement so the routed handler
/// can read the exact session that was checked before dispatch.
#[derive(Clone, Debug)]
pub(crate) struct PendingHttpAgent {
    wait: Arc<Mutex<Option<BindWait>>>,
    // Only settled values belong here. The pending future itself is Send, not Sync.
    settled: Arc<OnceLock<Option<SessionRef>>>,
}

impl PendingHttpAgent {
    fn new(wait: BindWait) -> Self {
        Self {
            wait: Arc::new(Mutex::new(Some(wait))),
            settled: Arc::new(OnceLock::new()),
        }
    }

    pub(crate) async fn settle(&self) -> McpTokenAuthOutcome {
        if let Some(outcome) = self.settled.get() {
            return settled_auth_outcome(outcome.as_ref());
        }
        // Hold the lock through settlement so every caller of this request sees one result.
        let mut guard = self.wait.lock().await;
        if let Some(outcome) = self.settled.get() {
            return settled_auth_outcome(outcome.as_ref());
        }
        // If the request was cancelled after taking the wait, it can no longer authorize
        // dispatch. Another HTTP request starts with a fresh wait from the registry.
        let Some(wait) = guard.take() else {
            return McpTokenAuthOutcome::Rejected;
        };
        let session = match wait.settle().await {
            McpTokenAuthOutcome::Authenticated(session) => Some(session),
            _ => None,
        };
        let answer = settled_auth_outcome(session.as_ref());
        let _ = self.settled.set(session);
        answer
    }

    pub(crate) fn resolved_caller(&self) -> Option<McpAuthenticatedCaller> {
        self.settled
            .get()
            .and_then(Option::as_ref)
            .cloned()
            .map(McpAuthenticatedCaller::Session)
    }
}

fn settled_auth_outcome(session: Option<&SessionRef>) -> McpTokenAuthOutcome {
    session.map_or(McpTokenAuthOutcome::Rejected, |session| {
        McpTokenAuthOutcome::Authenticated(session.clone())
    })
}

/// The request carried a credential the listener does not take: HTTP 401.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Unauthorized;

pub(crate) fn check_listener_credentials(
    headers: &HeaderMap,
    daemon: bool,
    proxied: bool,
    allow_ticket: bool,
) -> Result<(), Unauthorized> {
    let authorization = single_header(headers, axum::http::header::AUTHORIZATION.as_str())?;
    let ticket = authorization.and_then(|value| value.strip_prefix(SWITCHBOARD_TICKET_SCHEME));
    if !allow_ticket && ticket.is_some() {
        return Err(Unauthorized);
    }
    if (daemon || proxied)
        && (ticket.and_then(credential_text).is_none()
            || headers.contains_key(LOCAL_OWNER_PROOF_HEADER))
    {
        return Err(Unauthorized);
    }
    Ok(())
}

/// Checks the request's one credential.
pub(crate) async fn verify_request_credentials(
    headers: &HeaderMap,
    agent_tokens: Option<&Arc<dyn SessionMcpTokenAuthenticator>>,
    read_admission: Option<&SessionReadAdmission>,
) -> Result<VerifiedHttpCaller, Unauthorized> {
    let authorization = single_header(headers, axum::http::header::AUTHORIZATION.as_str())?;
    let proof = single_header(headers, LOCAL_OWNER_PROOF_HEADER)?;
    let Some(authorization) = authorization else {
        return match proof {
            None => Ok(VerifiedHttpCaller::Agent(McpAuthenticatedCaller::Unproven)),
            Some(_) => Err(Unauthorized),
        };
    };
    if let Some(token) = authorization.strip_prefix(BEARER_SCHEME) {
        if proof.is_some() {
            return Err(Unauthorized);
        }
        return agent_session(token, agent_tokens.ok_or(Unauthorized)?);
    }
    let admission = read_admission.ok_or(Unauthorized)?;
    if let Some(token) = authorization.strip_prefix(SWITCHBOARD_TICKET_SCHEME) {
        return Ok(VerifiedHttpCaller::Reader(
            ticket_reader(admission, token, proof).await,
        ));
    }
    if let Some(token) = authorization.strip_prefix(LOCAL_OWNER_SCHEME) {
        if proof.is_some() {
            return Err(Unauthorized);
        }
        return Ok(VerifiedHttpCaller::Reader(local_owner_reader(
            admission, token,
        )));
    }
    Err(Unauthorized)
}

/// The value of a header that may appear at most once, as visible ASCII.
fn single_header<'headers>(
    headers: &'headers HeaderMap,
    name: &str,
) -> Result<Option<&'headers str>, Unauthorized> {
    let mut values = headers.get_all(name).iter();
    match (values.next(), values.next()) {
        (None, _) => Ok(None),
        (Some(_), Some(_)) => Err(Unauthorized),
        (Some(value), None) => value.to_str().map(Some).map_err(|_| Unauthorized),
    }
}

fn credential_text(token: &str) -> Option<&str> {
    (!token.is_empty() && !token.chars().any(char::is_whitespace)).then_some(token)
}

fn agent_session(
    token: &str,
    authenticator: &Arc<dyn SessionMcpTokenAuthenticator>,
) -> Result<VerifiedHttpCaller, Unauthorized> {
    let token = credential_text(token).ok_or(Unauthorized)?;
    match authenticator.authenticate(token) {
        McpTokenAuthOutcome::Authenticated(session) => Ok(VerifiedHttpCaller::Agent(
            McpAuthenticatedCaller::Session(session),
        )),
        McpTokenAuthOutcome::AwaitingBind(wait) => Ok(VerifiedHttpCaller::PendingAgent(
            PendingHttpAgent::new(wait),
        )),
        McpTokenAuthOutcome::Rejected => Err(Unauthorized),
    }
}

async fn ticket_reader(
    admission: &SessionReadAdmission,
    token: &str,
    proof: Option<&str>,
) -> ReadCaller {
    // The cap is checked on the encoded bytes, before anything decodes or verifies them.
    if token.len() > MAX_SWITCHBOARD_TICKET_BYTES {
        return ReadCaller::Refused;
    }
    let Some(token) = credential_text(token) else {
        return ReadCaller::Refused;
    };
    let admitted = match admission
        .ticket_authority
        .admit(
            &admission.feed_binding,
            token.as_bytes(),
            &MacMlDsa65Verifier,
        )
        .await
    {
        Ok(admitted) => admitted,
        Err(TicketAdmissionRefusal::AuthorityUnavailable) => {
            return ReadCaller::AuthorityUnavailable;
        }
        Err(_) => return ReadCaller::Refused,
    };
    let Some(proof) = proof else {
        return ReadCaller::PersonReadTicket(admitted.principal);
    };
    let Some(proof) = credential_text(proof) else {
        return ReadCaller::Refused;
    };
    admission
        .local_owner_proofs
        .verify(proof, &admission.machine_id, admission.now_ms())
        .ok()
        .and_then(|verified| verified.local_owner_with_ticket_principal(&admitted).ok())
        .map_or(
            ReadCaller::Refused,
            ReadCaller::LocalOwnerWithWorkspaceTicket,
        )
}

fn local_owner_reader(admission: &SessionReadAdmission, token: &str) -> ReadCaller {
    credential_text(token)
        .and_then(|token| {
            admission
                .local_owner_proofs
                .verify(token, &admission.machine_id, admission.now_ms())
                .ok()
        })
        .and_then(|verified| verified.local_owner_principal().ok())
        .map_or(ReadCaller::Refused, ReadCaller::LocalOwnerOnly)
}

/// The session read tools, each with the readers it admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SessionReadTool {
    Inspect,
    Page,
    Follow,
    Search,
    WaitingApprovals,
    Load,
    LoadQuery,
}

impl SessionReadTool {
    pub(crate) const ALL: [Self; 7] = [
        Self::Inspect,
        Self::Page,
        Self::Follow,
        Self::Search,
        Self::WaitingApprovals,
        Self::Load,
        Self::LoadQuery,
    ];

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Inspect => "session_read_inspect",
            Self::Page => "session_read_page",
            Self::Follow => "session_read_follow",
            Self::Search => "session_read_search",
            Self::WaitingApprovals => "session_read_waiting_approvals",
            Self::Load => "session_read_load",
            Self::LoadQuery => "session_read_load_query",
        }
    }

    pub(crate) fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }
}

impl ReadCaller {
    /// The principal this caller reads as for `tool`, or `None` when the caller may not use it:
    /// a ticket alone never loads, and a refused credential uses nothing.
    pub(crate) fn principal_for(&self, tool: SessionReadTool) -> Option<&VerifiedReadPrincipal> {
        match self {
            Self::PersonReadTicket(principal) => {
                (tool != SessionReadTool::Load).then_some(principal)
            }
            Self::LocalOwnerOnly(principal) | Self::LocalOwnerWithWorkspaceTicket(principal) => {
                Some(principal)
            }
            Self::Refused | Self::AuthorityUnavailable => None,
        }
    }
}

#[cfg(test)]
#[path = "session_read_admission_test.rs"]
mod tests;
