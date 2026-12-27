//! `codex-router session admit`: admit a directly opened interactive chat on this Mac.
//!
//! A new chat is admitted only with its Mac owner's approved `session_admission` (D119,
//! P1): the first admit queues the approval without credentials. The admit naming the
//! approved id registers it. Admission registers the session with Central through
//! [`InteractiveSessionCredentials`],
//! keeps its sealed secret in `credentials.sqlite`, and gives the session a persistent Hop 1
//! bearer token through an [`InteractiveSessionBearers`] port, bound to the exact
//! `SessionRef` the MCP endpoints check.
//!
//! The MCP client of a directly opened chat has no token to send. Once its admission is
//! complete, MCP calls on this Mac may name the chat without one
//! ([`InteractiveSessionBearers::believe`]); the token file serves the command line.
//!
//! Five rules hold the security of an admitted session:
//! - One admission runs at a time, from the credential lookup through the token file write
//!   to the live binding, so two concurrent admits of one session can never leave the file
//!   on disk and the live binding holding different tokens.
//! - An admitted session is marked bearer-required before its credential is looked up or
//!   saved, and admission then waits until every bearerless call that named the session
//!   before the mark has ended. So no call that passed the bearer check before admission
//!   can act on the credential admission commits. The mark stays even when the token
//!   cannot be issued or reloaded.
//! - No interactive credential proves anything until a reload has marked every stored
//!   interactive credential bearer-required. A reload that cannot read the store leaves
//!   every interactive proof refused; the next admission tries the reload again.
//! - A retired service writes and binds nothing: the Host retires it before revoking the
//!   registry it binds into, and the check runs under the admission lock.
//! - A session whose credential already matches this Mac's stored enrollment is
//!   re-admitted without Central: its token is repaired locally even while the link is down.

use std::{future::Future, path::PathBuf, pin::Pin, sync::Arc, sync::OnceLock};

use collaboration_protocol::{EndpointId, EndpointRef, SessionId, SessionRef, UuidIdentity};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use workspace_ids::{CentralSessionId, MachineId, SessionApprovalId, WorkspaceId};

use crate::{
    InteractiveAdmissionDisposition, InteractiveAdmissionFailure, InteractiveAdmissionRequest,
    InteractiveAdmissionStep, InteractiveHarness, InteractiveSessionCredentials,
    PendingInteractiveAdmission, UnknownInteractiveHarness,
};

/// Why an admitted session's token file could not be issued or reloaded, and what the
/// operator does about it. The token is never included.
#[derive(Debug, thiserror::Error)]
#[error("{refusal}")]
pub struct BearerFileRefusal {
    refusal: Box<dyn std::error::Error + Send + Sync>,
    next_step: String,
    pub(crate) temporary_io: bool,
}

impl BearerFileRefusal {
    /// `next_step` is the operator's repair for this exact refusal: a refused token file,
    /// its directory and the Router root each need a different fix.
    pub fn new(refusal: impl std::error::Error + Send + Sync + 'static, next_step: String) -> Self {
        Self {
            refusal: Box::new(refusal),
            next_step,
            temporary_io: false,
        }
    }

    /// Preserve transient file I/O across the bearer port without exposing file custody.
    pub fn temporary_io(
        refusal: impl std::error::Error + Send + Sync + 'static,
        next_step: String,
    ) -> Self {
        Self {
            temporary_io: true,
            ..Self::new(refusal, next_step)
        }
    }

    /// The operator's repair for this refusal.
    #[must_use]
    pub fn next_step(&self) -> &str {
        &self.next_step
    }
}

/// Whether a reload found the admitted session's token file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BearerAdoption {
    Rebound,
    Missing,
}

/// Resolves once no bearerless call naming the session is in flight.
pub type BearerlessCallsEnded<'call> = Pin<Box<dyn Future<Output = ()> + Send + 'call>>;

/// The persistent Hop 1 bearer custody the Host composes for admission.
pub trait InteractiveSessionBearers: Send + Sync {
    /// Requires a bearer token on every coordination and workspace call naming `session`.
    /// Answers whether the requirement is new.
    fn require_bearer(&self, session: &SessionRef) -> bool;
    /// Resolves once no bearerless call naming `session` is in flight. Called after
    /// [`Self::require_bearer`], so no new one can start.
    fn bearerless_calls_ended<'call>(
        &'call self,
        session: &'call SessionRef,
    ) -> BearerlessCallsEnded<'call>;
    /// Lifts a requirement this admission added before the session held any credential.
    fn release_bearer_requirement(&self, session: &SessionRef);
    /// Binds `session`'s private token file, writing a fresh token when none exists; an
    /// existing unsafe or malformed file is refused, never overwritten. Answers the file.
    fn issue(&self, session: &SessionRef) -> Result<PathBuf, BearerFileRefusal>;
    /// Re-binds `session`'s existing token file; never writes one.
    fn adopt(&self, session: &SessionRef) -> Result<BearerAdoption, BearerFileRefusal>;
    /// Lets MCP calls on this Mac name `session`, whose admission is complete, without a
    /// token: the MCP client of a directly opened chat has none to send.
    fn believe(&self, session: &SessionRef);
    /// Makes `sessions`, every chat admitted under the active enrollment, the only ones MCP
    /// calls on this Mac may name without a token.
    fn believe_only(&self, sessions: Vec<SessionRef>);
}

/// The operator's admission request before validation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InteractiveAdmissionInput {
    pub session_id: String,
    pub workspace_id: String,
    pub harness: Option<String>,
    /// The Mac owner's approved `session_admission` (D119, P1); without one a new chat
    /// only raises an approval.
    pub approval_id: Option<String>,
}

/// What one admission did: admitted the chat, or raised its owner approval.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InteractiveAdmissionOutcome {
    Admitted(InteractiveAdmission),
    PendingApproval(PendingInteractiveAdmission),
}

/// What `codex-router session admit` reports for a chat waiting for its Mac owner's
/// approval: no credential or token was issued.
#[derive(Clone, Debug, serde::Deserialize, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingSessionAdmissionSummary {
    pub approval_id: String,
    pub session_id: String,
    pub workspace_id: String,
    pub harness: String,
    pub endpoint_id: String,
    pub expires_at: String,
}

impl From<PendingInteractiveAdmission> for PendingSessionAdmissionSummary {
    fn from(pending: PendingInteractiveAdmission) -> Self {
        Self {
            approval_id: pending.approval_id.as_str().to_owned(),
            session_id: String::from(pending.session.session_id),
            workspace_id: pending.workspace_id.as_str().to_owned(),
            harness: pending.harness.as_str().to_owned(),
            endpoint_id: String::from(pending.session.endpoint.endpoint_id),
            expires_at: pending
                .expires_at
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        }
    }
}

/// One admitted session, as the operator is told about it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InteractiveAdmission {
    pub session: SessionRef,
    /// The enrolled machine id the session was admitted under.
    pub machine_id: MachineId,
    pub central_session_id: CentralSessionId,
    pub workspace_id: WorkspaceId,
    pub harness: InteractiveHarness,
    pub token_file: PathBuf,
    pub disposition: InteractiveAdmissionDisposition,
}

/// What `codex-router session admit` reports for one admitted session: the Host's
/// operator-socket answer, and the CLI's `--json` output.
#[derive(Clone, Debug, serde::Deserialize, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdmittedSessionSummary {
    pub session_id: String,
    pub central_session_id: String,
    pub workspace_id: String,
    pub harness: String,
    pub endpoint_id: String,
    pub token_file_path: PathBuf,
    pub already_admitted: bool,
    /// The enrolled machine id. Optional because a CLI can read the answer of a running Host
    /// that predates this field; that admission still succeeded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_id: Option<String>,
    /// The session's message address: the enrolled machine id and the session id. Optional
    /// for the same reason as `machine_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dm_address: Option<workspace_ids::SessionRef>,
}

impl From<InteractiveAdmission> for AdmittedSessionSummary {
    fn from(admitted: InteractiveAdmission) -> Self {
        // The session id was validated as a Fleet session id before admission.
        let dm_address =
            workspace_ids::SessionId::try_from(String::from(admitted.session.session_id.clone()))
                .ok()
                .map(|session_id| workspace_ids::SessionRef {
                    machine_id: admitted.machine_id.clone(),
                    session_id,
                });
        Self {
            machine_id: Some(admitted.machine_id.as_str().to_owned()),
            dm_address,
            session_id: String::from(admitted.session.session_id),
            central_session_id: admitted.central_session_id.as_str().to_owned(),
            workspace_id: admitted.workspace_id.as_str().to_owned(),
            harness: admitted.harness.as_str().to_owned(),
            endpoint_id: String::from(admitted.session.endpoint.endpoint_id),
            token_file_path: admitted.token_file,
            already_admitted: admitted.disposition
                == InteractiveAdmissionDisposition::AlreadyAdmitted,
        }
    }
}

/// Why the session was not admitted.
#[derive(Debug, thiserror::Error)]
pub enum InteractiveAdmissionRefusal {
    #[error("invalid session ID {0:?}")]
    InvalidSessionId(String),
    #[error("invalid workspace ID {0:?}")]
    InvalidWorkspaceId(String),
    #[error("invalid approval ID {0:?}")]
    InvalidApprovalId(String),
    #[error("a harness is required: pass --harness antigravity, claude, codex or cursor")]
    HarnessRequired,
    #[error(transparent)]
    UnknownHarness(#[from] UnknownInteractiveHarness),
    #[error(
        "this Host's Central message system has not started; check `codex-router host status` and `codex-router enrollment status`"
    )]
    NotReady,
    #[error(
        "this Host's collaboration runtime is stopping; run `codex-router session admit` again once it has restarted"
    )]
    Retired,
    #[error(
        "the admitted sessions stored in credentials.sqlite could not be read ({0}); every admitted session's proof stays refused until they can be. Check `codex-router host status` and `codex-router enrollment status`, then run `codex-router session admit` again"
    )]
    StoredSessionsUnreadable(InteractiveAdmissionFailure),
    #[error("{0}")]
    Admission(#[from] InteractiveAdmissionFailure),
    #[error(
        "the session is admitted, but its token file was refused: {0}. The Router's MCP tools work in this chat; the agent-collaboration command line stays refused until the file is fixed. {next}",
        next = .0.next_step()
    )]
    BearerFile(BearerFileRefusal),
}

/// What a token reload found.
#[derive(Debug, Default)]
pub struct BearerReloadReport {
    /// Admitted sessions whose token file was bound again.
    pub rebound: usize,
    /// Admitted sessions with no token file, which only the command line reads.
    pub missing: usize,
    /// Admitted sessions whose token file was refused; only the command line reads it.
    pub refused: Vec<(SessionRef, BearerFileRefusal)>,
    /// Interactive credentials outside this Mac's active enrollment. They prove nothing
    /// and no token is bound for them; MCP calls naming them stay refused.
    pub outside_active_enrollment: usize,
}

/// The Host's interactive-session admission service, shared by the operator socket and
/// startup.
pub struct InteractiveSessionAdmissionService {
    pub(crate) credentials: Arc<OnceLock<InteractiveSessionCredentials>>,
    bearers: Arc<dyn InteractiveSessionBearers>,
    service_id: UuidIdentity,
    pub(crate) admissions: Mutex<()>,
    pub(crate) pending: Option<crate::pending_admission_queue::PendingAdmissionQueue>,
    pub(crate) preferences: Option<crate::WorkspacePreferences>,
    /// Cancelled when the collaboration runtime that composed this service stops.
    pub(crate) retired: CancellationToken,
}

impl InteractiveSessionAdmissionService {
    /// `retired` is cancelled when the collaboration runtime stops; after that the service
    /// writes and binds nothing.
    pub fn new(
        credentials: Arc<OnceLock<InteractiveSessionCredentials>>,
        bearers: Arc<dyn InteractiveSessionBearers>,
        service_id: UuidIdentity,
        retired: CancellationToken,
    ) -> Self {
        Self {
            credentials,
            bearers,
            service_id,
            admissions: Mutex::new(()),
            pending: None,
            preferences: None,
            retired,
        }
    }

    #[must_use]
    pub fn with_pending_admission_store(mut self, root: &std::path::Path) -> Self {
        self.pending = Some(crate::pending_admission_queue::PendingAdmissionQueue::new(
            root,
        ));
        self
    }

    /// Ask this Mac's owner to allow one exact full-access create or elevation
    /// (D119, P1). Nothing is stored; the approval is used later by the create
    /// or settings change that names its id.
    pub async fn request_full_access(
        &self,
        input: &crate::FullAccessApprovalInput,
    ) -> Result<crate::SessionApprovalSummary, crate::SessionApprovalCallRefusal> {
        let credentials = self
            .credentials
            .get()
            .ok_or(crate::FullAccessApprovalRefusal::CentralUnavailable)?;
        credentials.request_full_access(input).await
    }

    /// Read one of this Mac's session approvals as it stands now, so the
    /// operator can wait for the owner's decision.
    pub async fn check_session_approval(
        &self,
        approval_id: &str,
    ) -> Result<crate::SessionApprovalSummary, crate::SessionApprovalCallRefusal> {
        let credentials = self
            .credentials
            .get()
            .ok_or(crate::FullAccessApprovalRefusal::CentralUnavailable)?;
        credentials.check_session_approval(approval_id).await
    }

    /// Retires the service and waits for any admission's critical section to end. Once
    /// this resolves, no admission of this service writes a token file or binds a token.
    pub async fn retire(&self) {
        self.retired.cancel();
        let _no_admission_running = self.admissions.lock().await;
    }

    /// Admits one interactive session: re-admits one this Mac already holds, raises the Mac
    /// owner's approval for a new one, or registers a new one with its approved approval id,
    /// then binds its persistent Hop 1 token. Re-admitting an admitted session keeps its
    /// credential and token, and repairs a missing token file. A pending approval queues only the request.
    pub async fn admit(
        &self,
        input: InteractiveAdmissionInput,
    ) -> Result<InteractiveAdmissionOutcome, InteractiveAdmissionRefusal> {
        self.admit_inner(input, None, None).await
    }

    pub async fn admit_selected(
        &self,
        input: InteractiveAdmissionInput,
        selection: &crate::AdmissionSelection,
    ) -> Result<InteractiveAdmissionOutcome, InteractiveAdmissionRefusal> {
        if selection.choice.workspace_id.as_str() != input.workspace_id
            || (input.approval_id.is_some()
                != (selection.choice.workspace_source == crate::WorkspaceSource::Approval))
        {
            return Err(InteractiveAdmissionFailure::ApprovalMismatch.into());
        }
        self.admit_inner(input, Some(selection), None).await
    }

    pub(crate) async fn admit_inner(
        &self,
        input: InteractiveAdmissionInput,
        selection: Option<&crate::AdmissionSelection>,
        claim: Option<&switchboard_message_system::pending_session_admission_store::PendingSessionAdmissionRow>,
    ) -> Result<InteractiveAdmissionOutcome, InteractiveAdmissionRefusal> {
        let workspace_id = input.workspace_id.parse::<WorkspaceId>().map_err(|_| {
            InteractiveAdmissionRefusal::InvalidWorkspaceId(input.workspace_id.clone())
        })?;
        let approval_id = input
            .approval_id
            .as_deref()
            .map(|approval| {
                approval.parse::<SessionApprovalId>().map_err(|_| {
                    InteractiveAdmissionRefusal::InvalidApprovalId(approval.to_owned())
                })
            })
            .transpose()?;
        let harness = InteractiveHarness::parse(
            input
                .harness
                .as_deref()
                .ok_or(InteractiveAdmissionRefusal::HarnessRequired)?,
        )?;
        let session = self.session_ref(harness, &input.session_id)?;
        let credentials = self
            .credentials
            .get()
            .ok_or(InteractiveAdmissionRefusal::NotReady)?;
        let _admitting = self.admissions.lock().await;
        if self.retired.is_cancelled() {
            return Err(InteractiveAdmissionRefusal::Retired);
        }
        if let Some(row) = claim {
            let queue = self
                .pending
                .as_ref()
                .ok_or(InteractiveAdmissionRefusal::NotReady)?;
            if row.expires_at <= credentials.clock.utc_now()
                || !queue
                    .is_current(row)
                    .await
                    .map_err(|()| InteractiveAdmissionFailure::Store)?
            {
                return Err(InteractiveAdmissionFailure::ApprovalMismatch.into());
            }
        }
        if !credentials.interactive_proofs_open() {
            // The startup reload could not protect every stored credential; try again
            // before anything new is stored.
            self.reload_locked(credentials)
                .await
                .map_err(InteractiveAdmissionRefusal::StoredSessionsUnreadable)?;
        }
        let newly_required = self.bearers.require_bearer(&session);
        // A bearerless call that passed the bearer check before the mark may still be
        // running; it must end before the credential it could use is committed.
        tokio::select! {
            () = self.retired.cancelled() => return Err(InteractiveAdmissionRefusal::Retired),
            () = self.bearers.bearerless_calls_ended(&session) => {}
        }
        let admitted = tokio::select! {
            // A stopping runtime abandons the exchange; Central rotates an unconfirmed
            // secret on the next admission, and the mark stays with the retiring registry.
            () = self.retired.cancelled() => return Err(InteractiveAdmissionRefusal::Retired),
            admitted = credentials.admit_bound(InteractiveAdmissionRequest {
                session: session.clone(),
                workspace_id,
                harness,
                approval_id,
            },selection, self.pending.as_ref().filter(|_| claim.is_none())) => admitted,
        };
        // Lift a requirement this attempt added only when no credential exists, so nothing
        // can prove the session; a held credential stays bearer-protected.
        let release_if_uncredentialed = async || {
            if newly_required
                && let Ok(agent_session_id) =
                    workspace_ids::SessionId::try_from(input.session_id.clone())
                && matches!(
                    credentials.holds_credential(&agent_session_id).await,
                    Ok(false)
                )
            {
                self.bearers.release_bearer_requirement(&session);
            }
        };
        let admitted = match admitted {
            Ok(InteractiveAdmissionStep::Admitted(admitted)) => admitted,
            Ok(InteractiveAdmissionStep::PendingApproval(pending)) => {
                release_if_uncredentialed().await;
                return Ok(InteractiveAdmissionOutcome::PendingApproval(pending));
            }
            Err(failure) => {
                release_if_uncredentialed().await;
                return Err(failure.into());
            }
        };
        // Checked under the admission lock: `retire` waits for it, then the Host revokes
        // the registry, so a stopping runtime's admission never writes or binds a token.
        if self.retired.is_cancelled() {
            return Err(InteractiveAdmissionRefusal::Retired);
        }
        // Before the token file, which only the command line reads: a refused or unwritable
        // file never keeps the chat's MCP tools from working.
        self.bearers.believe(&session);
        let token_file = self
            .bearers
            .issue(&session)
            .map_err(InteractiveAdmissionRefusal::BearerFile)?;
        if claim.is_none()
            && let Some(queue) = &self.pending
        {
            queue.forget_session(&session).await;
        }
        Ok(InteractiveAdmissionOutcome::Admitted(
            InteractiveAdmission {
                session,
                machine_id: admitted.machine_id,
                central_session_id: admitted.central_session_id,
                workspace_id: admitted.workspace_id,
                harness: admitted.harness,
                token_file,
                disposition: admitted.disposition,
            },
        ))
    }

    /// Requires a bearer for every stored interactive credential, binds the token file of
    /// each one under the active enrollment again, and only then lets interactive
    /// credentials prove anything. Runs before the MCP endpoints serve. On an error every
    /// interactive proof stays refused.
    pub async fn reload_bearers(&self) -> Result<BearerReloadReport, InteractiveAdmissionFailure> {
        let Some(credentials) = self.credentials.get() else {
            return Ok(BearerReloadReport::default());
        };
        let _admitting = self.admissions.lock().await;
        if self.retired.is_cancelled() {
            return Ok(BearerReloadReport::default());
        }
        self.reload_locked(credentials).await
    }

    async fn reload_locked(
        &self,
        credentials: &InteractiveSessionCredentials,
    ) -> Result<BearerReloadReport, InteractiveAdmissionFailure> {
        let stored = credentials.stored_interactive_sessions().await?;
        let mut report = BearerReloadReport::default();
        let admitted_now: Vec<SessionRef> = stored
            .active
            .iter()
            .map(|admitted| admitted.session.clone())
            .collect();
        let mut sessions =
            Vec::with_capacity(stored.outside_active_enrollment.len() + stored.active.len());
        // A credential outside the active enrollment proves nothing, but it is still marked:
        // the enrollment read can fail, and a credential misjudged as stale must never be
        // left provable without a bearer once the enrollment reads again.
        for session in &stored.outside_active_enrollment {
            self.bearers.require_bearer(session);
            sessions.push(session.clone());
        }
        report.outside_active_enrollment = stored.outside_active_enrollment.len();
        for admitted in stored.active {
            let session = admitted.session;
            self.bearers.require_bearer(&session);
            sessions.push(session.clone());
            match self.bearers.adopt(&session) {
                Ok(BearerAdoption::Rebound) => report.rebound += 1,
                Ok(BearerAdoption::Missing) => report.missing += 1,
                Err(refusal) => report.refused.push((session, refusal)),
            }
        }
        for session in &sessions {
            tokio::select! {
                biased;
                () = self.retired.cancelled() => return Ok(report),
                () = self.bearers.bearerless_calls_ended(session) => {}
            }
        }
        if self.retired.is_cancelled() {
            return Ok(report);
        }
        credentials.open_interactive_proofs();
        self.bearers.believe_only(admitted_now);
        Ok(report)
    }

    pub(crate) fn session_ref(
        &self,
        harness: InteractiveHarness,
        session_id: &str,
    ) -> Result<SessionRef, InteractiveAdmissionRefusal> {
        let invalid = || InteractiveAdmissionRefusal::InvalidSessionId(session_id.to_owned());
        workspace_ids::SessionId::try_from(session_id.to_owned()).map_err(|_| invalid())?;
        Ok(SessionRef {
            endpoint: EndpointRef {
                service_id: self.service_id.clone(),
                endpoint_id: EndpointId::try_from(harness.endpoint_id().to_owned())
                    .map_err(|_| InteractiveAdmissionRefusal::HarnessRequired)?,
            },
            session_id: SessionId::try_from(session_id.to_owned()).map_err(|_| invalid())?,
        })
    }
}

#[cfg(test)]
#[path = "interactive_session_admission_test.rs"]
pub(crate) mod tests;
