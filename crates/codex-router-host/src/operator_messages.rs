//! Bounded versioned operator messages and codecs.
//!
//! The operator socket stays separate from the collaboration MCP server on
//! purpose. It is the Host lifecycle channel (status, Host restart, app-server
//! and Router restarts, Codex update): a newly installed CLI uses it to make
//! the still-running older Host replace itself, so its wire must stay
//! compatible across releases. Host lifecycle controls are not part of the
//! collaboration API cutover; separate Host work owns them.

use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;
use thiserror::Error;

use crate::HostSnapshot;
use switchboard_account_contracts as accounts;
use switchboard_session_registration::{
    AdmittedSessionSummary, PendingSessionAdmissionSummary, SessionApprovalSummary,
};
use switchboard_ticket_authority::IssuedLocalOwnerProof;

/// Current private operator protocol version.
pub const OPERATOR_PROTOCOL_VERSION: u16 = 1;
/// Maximum bytes accepted for one newline-delimited request or response frame.
pub const MAX_OPERATOR_FRAME_BYTES: usize = 64 * 1024;

/// One request accepted by the host owner.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum OperatorRequest {
    /// Observe current state.
    Status,
    /// Wait for this host lifetime's startup terminal state.
    AwaitHostStart,
    /// Request the existing signal-driven orderly shutdown. Process exit is the result.
    StopHost,
    /// Replace the whole Host with the invoking CLI executable.
    RestartHost {
        /// Absolute installed CLI path selected by the caller.
        executable: PathBuf,
    },
    /// Restart the retained app-server.
    RestartAppServer,
    /// Run the conditional managed Codex update.
    UpdateCodex,
    /// Restart the retained router child.
    RestartRouter,
    /// Select a workspace for admission, poll an approval, or manage workspace defaults.
    SessionWorkspace {
        action: switchboard_session_registration::WorkspaceAction,
    },
    /// Bind an already admitted interactive chat to its local Rex pane after checking
    /// the operator socket peer. Failure leaves the session's admission intact.
    BindRexSurface {
        session_id: String,
        harness: String,
        rex_server: String,
        rex_block: String,
    },
    /// List the chats that run in Rex, whether a waiting message can reach each, and how the last
    /// try ended. Not a lifecycle mutation.
    RexPanes,
    /// Inspect the running Host without launching a provider.
    HarnessAccountsStatus {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        harness: Option<accounts::AccountHarnessKind>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile_id: Option<accounts::AccountProfileId>,
    },
    /// Admit a directly opened interactive chat. A new chat first requests the Mac
    /// owner's approval. With the approved id it registers with Central and receives
    /// a persistent Hop 1 bearer token.
    AdmitSession {
        selection: Box<switchboard_session_registration::AdmissionSelection>,
        session_id: String,
        workspace_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        harness: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approval_id: Option<String>,
    },
    /// Read one of this Mac's session approvals as Central has it now, so the
    /// operator can wait for the Mac owner's decision (D119, D122). Not a
    /// lifecycle mutation.
    CheckSessionApproval { approval_id: String },
    /// Ask this Mac's owner to allow one exact full-access create or elevation
    /// (`session_full_access`, D119 P1). Nothing is stored; the create or
    /// settings change that names the approved id uses it once. Not a
    /// lifecycle mutation.
    RequestFullAccess {
        workspace_id: String,
        /// The agent the target runs under: `claude`, `cursor` or `antigravity`.
        harness: String,
        target: FullAccessTargetRequest,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Issue a 60-second local owner proof (`pq-cryptography/R10`) for the person this Mac's
    /// current enrollment names as its owner (`initiative/D135`), to the owner's OS user
    /// only. Refused when the Mac is not enrolled or the enrollment names no owner. Not a
    /// lifecycle mutation.
    IssueLocalOwnerProof,
}

/// The one create or elevation a full-access request names.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FullAccessTargetRequest {
    /// The Router start whose create operation id is `operation_id`.
    Create { operation_id: String },
    /// The running Router-started session registered as `central_session_id`,
    /// whose chat id is `session_id`.
    Elevate {
        central_session_id: String,
        session_id: String,
    },
}

impl OperatorRequest {
    /// Returns whether the request needs exclusive mutation ownership.
    #[must_use]
    pub const fn is_mutating(&self) -> bool {
        matches!(
            self,
            Self::RestartHost { .. }
                | Self::RestartAppServer
                | Self::UpdateCodex
                | Self::RestartRouter
        )
    }
}

/// Nonterminal progress emitted only while the same connection remains valid.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HostProgress {
    /// Preparation work for an app-server operation is beginning.
    PreparingAppServer,
    /// Whole-Host replacement is beginning ordered child teardown before re-exec.
    ReplacementStarting,
    /// The managed app-server is stopping.
    StoppingAppServer,
    /// A replacement app-server has been spawned and is starting.
    StartingAppServer,
    /// Native app-server readiness converged; waiting for Remote Control.
    WaitingForRemoteControl,
    /// The app-server required forced process-group termination.
    AppServerKilled,
    /// The owned router is stopping.
    StoppingRouter,
    /// A replacement router is being prepared.
    PreparingRouter,
    /// A replacement router has been spawned and is starting.
    StartingRouter,
    /// The Host is re-executing its replacement command.
    ReExecuting,
    /// The router readiness probe converged.
    RouterReady,
    /// The app-server native endpoint converged.
    AppServerReady,
    /// Remote Control readiness converged.
    RemoteControlReady,
    /// Native readiness converged but Remote Control is degraded.
    RemoteControlDegraded,
    /// A managed Codex update is starting.
    UpdatingAppServer,
}

/// Terminal classification independent of presentation text.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalClassification {
    /// Requested readiness fully converged.
    Ready,
    /// Native operation converged while Remote Control remains degraded.
    LocalReadyRemoteDegraded,
    /// A required local boundary is unavailable.
    Unavailable,
    /// Requested mutation completed.
    Succeeded,
    /// Requested operation failed.
    Failed,
    /// Another mutation already owns serialization.
    Busy,
}

/// One terminal response carrying every live status dimension.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct HostTerminalResponse {
    request: Box<OperatorRequest>,
    classification: TerminalClassification,
    snapshot: Box<HostSnapshot>,
    message: String,
    /// The admitted session, on a successful `AdmitSession` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    admitted_session: Option<Box<AdmittedSessionSummary>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workspace_reply: Option<Box<switchboard_session_registration::WorkspaceReply>>,
    /// The approval a new chat is waiting for, on an `AdmitSession` that raised one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_session_admission: Option<Box<PendingSessionAdmissionSummary>>,
    /// The approval raised or read, on a `RequestFullAccess` or
    /// `CheckSessionApproval` that Central answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_approval: Option<Box<SessionApprovalSummary>>,
    /// The proof, on a successful `IssueLocalOwnerProof` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    local_owner_proof: Option<Box<IssuedLocalOwnerProof>>,
    /// The chats in Rex, on a successful `RexPanes` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rex_panes: Option<Box<RexPanesReport>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    harness_accounts_status: Option<Box<HarnessAccountsStatusReport>>,
}

/// What this Router run knows of the chats in Rex.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct RexPanesReport {
    /// `rex_fallback.enabled` in settings.jsonc. While it is off, no line is sent.
    pub enabled: bool,
    pub chats: Vec<RexChatReport>,
    /// Chats beyond the most that one answer holds.
    #[serde(default)]
    pub omitted: usize,
}

/// One chat in Rex.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct RexChatReport {
    pub session_id: String,
    pub pane: RexPaneReport,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_try: Option<RexTryReport>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RexPaneReport {
    Bound,
    NotBound { reason: String },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct RexTryReport {
    /// RFC 3339, UTC.
    pub at: String,
    pub outcome: String,
}

/// The running Host's account observations, bounded for one operator frame.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct HarnessAccountsStatusReport {
    pub enabled: bool,
    pub profiles: Vec<LiveHarnessAccountStatus>,
    pub reporter_fault: Option<String>,
    pub omitted: usize,
}

/// Only the shareable fields of a profile. No credential handle or owner identity.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct LiveHarnessAccountStatus {
    pub profile_id: accounts::AccountProfileId,
    pub label: String,
    pub harness: accounts::AccountHarnessKind,
    pub admin_status: accounts::ProfileAdminStatus,
    pub auth_method: accounts::HarnessAuthMethod,
    pub weekly_quota_floor_bps: Option<accounts::WeeklyQuotaFloorBps>,
    pub credit_usage_policy: accounts::CreditUsagePolicy,
    pub health_state: accounts::AccountHealthStateTag,
    pub principal_state: accounts::ProfilePrincipalStateTag,
    pub runtime_state: accounts::ProfileRuntimeStateTag,
    pub credits_summary: accounts::CreditsSummary,
    pub credits_blocked_by_policy: bool,
    pub windows: Vec<accounts::WindowExhaustionSummary>,
    pub active_sessions: u32,
    pub last_read_at_ms: Option<i64>,
    pub last_error: Option<accounts::ProfileIneligibilityReason>,
}

impl HarnessAccountsStatusReport {
    pub(crate) fn push_bounded(
        &mut self,
        profile: LiveHarnessAccountStatus,
        remaining: &mut usize,
    ) {
        let bytes = serde_json::to_vec(&profile).map_or(usize::MAX, |row| row.len() + 1);
        if let Some(left) = remaining.checked_sub(bytes) {
            *remaining = left;
            self.profiles.push(profile);
        } else {
            self.omitted += 1;
        }
    }
}

impl HostTerminalResponse {
    #[must_use]
    pub fn with_harness_accounts_status(mut self, report: HarnessAccountsStatusReport) -> Self {
        self.harness_accounts_status = Some(Box::new(report));
        self
    }
    pub fn harness_accounts_status(&self) -> Option<&HarnessAccountsStatusReport> {
        self.harness_accounts_status.as_deref()
    }
    #[must_use]
    pub fn with_workspace_reply(
        mut self,
        reply: switchboard_session_registration::WorkspaceReply,
    ) -> Self {
        self.workspace_reply = Some(Box::new(reply));
        self
    }
    pub fn workspace_reply(&self) -> Option<&switchboard_session_registration::WorkspaceReply> {
        self.workspace_reply.as_deref()
    }
    /// Creates one terminal response from lifecycle-owned state.
    #[must_use]
    pub fn new(
        request: OperatorRequest,
        classification: TerminalClassification,
        snapshot: HostSnapshot,
        message: String,
    ) -> Self {
        Self {
            request: Box::new(request),
            classification,
            snapshot: Box::new(snapshot),
            message,
            admitted_session: None,
            workspace_reply: None,
            pending_session_admission: None,
            session_approval: None,
            local_owner_proof: None,
            rex_panes: None,
            harness_accounts_status: None,
        }
    }

    /// Attaches the chats in Rex that a `RexPanes` listed.
    #[must_use]
    pub fn with_rex_panes(mut self, panes: RexPanesReport) -> Self {
        self.rex_panes = Some(Box::new(panes));
        self
    }

    /// The chats in Rex that a `RexPanes` listed.
    #[must_use]
    pub fn rex_panes(&self) -> Option<&RexPanesReport> {
        self.rex_panes.as_deref()
    }

    /// Attaches the proof a successful `IssueLocalOwnerProof` issued.
    #[must_use]
    pub fn with_local_owner_proof(mut self, proof: IssuedLocalOwnerProof) -> Self {
        self.local_owner_proof = Some(Box::new(proof));
        self
    }

    /// The proof a successful `IssueLocalOwnerProof` issued.
    #[must_use]
    pub fn local_owner_proof(&self) -> Option<&IssuedLocalOwnerProof> {
        self.local_owner_proof.as_deref()
    }

    /// Attaches the session approval a `RequestFullAccess` raised or a
    /// `CheckSessionApproval` read.
    #[must_use]
    pub fn with_session_approval(mut self, approval: SessionApprovalSummary) -> Self {
        self.session_approval = Some(Box::new(approval));
        self
    }

    /// The session approval a `RequestFullAccess` raised or a
    /// `CheckSessionApproval` read.
    #[must_use]
    pub fn session_approval(&self) -> Option<&SessionApprovalSummary> {
        self.session_approval.as_deref()
    }

    /// Attaches the approval an `AdmitSession` raised for a new chat.
    #[must_use]
    pub fn with_pending_session_admission(
        mut self,
        pending: PendingSessionAdmissionSummary,
    ) -> Self {
        self.pending_session_admission = Some(Box::new(pending));
        self
    }

    /// The approval an `AdmitSession` raised for a new chat.
    #[must_use]
    pub fn pending_session_admission(&self) -> Option<&PendingSessionAdmissionSummary> {
        self.pending_session_admission.as_deref()
    }

    /// Attaches the session a successful `AdmitSession` admitted.
    #[must_use]
    pub fn with_admitted_session(mut self, admitted: AdmittedSessionSummary) -> Self {
        self.admitted_session = Some(Box::new(admitted));
        self
    }

    /// The session a successful `AdmitSession` admitted.
    #[must_use]
    pub fn admitted_session(&self) -> Option<&AdmittedSessionSummary> {
        self.admitted_session.as_deref()
    }

    /// Returns the terminal classification.
    #[must_use]
    pub const fn classification(&self) -> TerminalClassification {
        self.classification
    }

    /// Returns the request that produced this terminal response.
    #[must_use]
    pub const fn request(&self) -> &OperatorRequest {
        &self.request
    }

    /// Returns the live snapshot captured with this terminal result.
    #[must_use]
    pub fn snapshot(&self) -> &HostSnapshot {
        self.snapshot.as_ref()
    }

    /// Returns the bounded human-readable terminal explanation.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

/// One progress or terminal frame on the operator connection.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "frame", content = "payload", rename_all = "snake_case")]
pub enum OperatorFrame {
    /// Nonterminal operation progress.
    Progress(HostProgress),
    /// Exactly one terminal result.
    Terminal(HostTerminalResponse),
}

impl OperatorFrame {
    /// Creates the exactly-one terminal result for an operator exchange.
    #[must_use]
    pub const fn terminal(response: HostTerminalResponse) -> Self {
        Self::Terminal(response)
    }

    /// Creates an immediate busy terminal result for a rejected mutation.
    #[must_use]
    pub fn busy(request: OperatorRequest, snapshot: HostSnapshot, message: String) -> Self {
        Self::Terminal(HostTerminalResponse {
            request: Box::new(request),
            classification: TerminalClassification::Busy,
            snapshot: Box::new(snapshot),
            message,
            admitted_session: None,
            workspace_reply: None,
            pending_session_admission: None,
            session_approval: None,
            local_owner_proof: None,
            rex_panes: None,
            harness_accounts_status: None,
        })
    }
}

/// Bounded operator request decoding failure.
#[derive(Debug, Error)]
pub enum OperatorProtocolError {
    /// Request exceeded the 64 KiB protocol limit.
    #[error("operator request exceeds the 64 KiB limit")]
    FrameTooLarge,
    /// One connection attempted more than one request.
    #[error("operator connection must contain exactly one request")]
    MultipleRequests,
    /// Request came from a different installed protocol version.
    #[error("operator protocol version mismatch: expected {expected}, received {actual}")]
    VersionMismatch {
        /// Version understood by this binary.
        expected: u16,
        /// Version provided by the caller.
        actual: u16,
    },
    /// JSON encoding or decoding failed.
    #[error("operator protocol JSON failed: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RequestEnvelope {
    protocol_version: u16,
    request: OperatorRequest,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct FrameEnvelope {
    protocol_version: u16,
    frame: OperatorFrame,
}

/// Encodes one request as a newline-delimited same-version frame.
pub fn encode_operator_request(
    request: &OperatorRequest,
) -> Result<Vec<u8>, OperatorProtocolError> {
    let mut encoded = serde_json::to_vec(&RequestEnvelope {
        protocol_version: OPERATOR_PROTOCOL_VERSION,
        request: request.clone(),
    })?;
    encoded.push(b'\n');
    Ok(encoded)
}

/// Decodes one complete connection payload and rejects additional requests.
pub fn decode_operator_request(payload: &[u8]) -> Result<OperatorRequest, OperatorProtocolError> {
    let frame = single_frame(payload)?;
    let envelope = serde_json::from_slice::<RequestEnvelope>(frame)?;
    if envelope.protocol_version != OPERATOR_PROTOCOL_VERSION {
        return Err(OperatorProtocolError::VersionMismatch {
            expected: OPERATOR_PROTOCOL_VERSION,
            actual: envelope.protocol_version,
        });
    }
    Ok(envelope.request)
}

/// Encodes one progress or terminal response as a versioned line.
pub fn encode_operator_frame(frame: &OperatorFrame) -> Result<Vec<u8>, OperatorProtocolError> {
    let mut encoded = serde_json::to_vec(&FrameEnvelope {
        protocol_version: OPERATOR_PROTOCOL_VERSION,
        frame: frame.clone(),
    })?;
    encoded.push(b'\n');
    Ok(encoded)
}

/// Decodes one complete response frame.
pub fn decode_operator_frame(payload: &[u8]) -> Result<OperatorFrame, OperatorProtocolError> {
    let frame = single_frame(payload)?;
    let envelope = serde_json::from_slice::<FrameEnvelope>(frame)?;
    if envelope.protocol_version != OPERATOR_PROTOCOL_VERSION {
        return Err(OperatorProtocolError::VersionMismatch {
            expected: OPERATOR_PROTOCOL_VERSION,
            actual: envelope.protocol_version,
        });
    }
    Ok(envelope.frame)
}

fn single_frame(payload: &[u8]) -> Result<&[u8], OperatorProtocolError> {
    if payload.len() > MAX_OPERATOR_FRAME_BYTES {
        return Err(OperatorProtocolError::FrameTooLarge);
    }
    let frame = payload.strip_suffix(b"\n").unwrap_or(payload);
    if frame.contains(&b'\n') {
        return Err(OperatorProtocolError::MultipleRequests);
    }
    Ok(frame)
}
