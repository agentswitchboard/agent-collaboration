//! Central registration and session proof for interactive sessions the Router did not launch.
//!
//! An interactive chat (Antigravity, Claude Code, Codex or Cursor opened directly by the
//! owner) has no row in `provider-operations.sqlite`. `codex-router session admit` first asks
//! Central for the Mac owner's `session_admission` approval (D119, P1); only with an approved
//! approval id does it register the chat as an ordinary session created by that approval and
//! keep its sealed secret in `credentials.sqlite`. Every interactive proof refuses a session that
//! has a managed provider registration, so a Router-launched session keeps its own custody path.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use codex_router_secret_store::{
    data_key_custody::KeychainDataKeyCustody,
    model::SecretStoreError,
    session_secret_sealer::{SessionSecret, SessionSecretContext, SessionSecretSealer},
};
use collaboration_protocol::SessionRef;
use fleet_identity_protocol::RegisterSessionRefusal;
use router_clock::RuntimeClock;
use switchboard_credentials_store::{
    CredentialsStore, SessionCredentialStoreError, SessionCredentialWrite, StoredCredentialState,
    StoredSessionCredential,
};
use switchboard_message_system::{CentralWorkPort, RegisteredWorkLink, WorkLinkEnrollment};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::SessionDesiredState;
use tokio::sync::Mutex;
use workspace_ids::{CentralSessionId, MachineId, SessionApprovalId, WorkspaceId};

mod interactive_admission_approval;
mod interactive_harness;
mod interactive_proof;

use interactive_admission_approval::AdmissionApprovalLookup;
pub use interactive_admission_approval::{AdmissionApprovalRefused, PendingInteractiveAdmission};
pub use interactive_harness::{InteractiveHarness, UnknownInteractiveHarness};

/// Local presence may veto a second writer without granting interactive access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocalSessionKind {
    InteractiveAdmitted,
    Managed,
    NotKnown,
}

/// One admission request after its fields were validated at the operator boundary.
#[derive(Clone, Debug)]
pub struct InteractiveAdmissionRequest {
    pub session: SessionRef,
    pub workspace_id: WorkspaceId,
    pub harness: InteractiveHarness,
    /// Without an explicit id, Central finds or raises this chat's approval.
    pub approval_id: Option<SessionApprovalId>,
}

/// What one admission did: admitted the chat, or raised its approval.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InteractiveAdmissionStep {
    Admitted(AdmittedInteractiveSession),
    PendingApproval(PendingInteractiveAdmission),
}

/// Whether this admission registered the session or found it already admitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InteractiveAdmissionDisposition {
    Registered,
    AlreadyAdmitted,
}

/// An interactive session this Mac holds a Central credential for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdmittedInteractiveSession {
    pub session: SessionRef,
    /// The enrolled machine the credential was registered under: the session's message
    /// address is this machine id with the session id.
    pub machine_id: MachineId,
    pub central_session_id: CentralSessionId,
    pub workspace_id: WorkspaceId,
    pub harness: InteractiveHarness,
    pub disposition: InteractiveAdmissionDisposition,
}

/// Why an interactive session was not admitted.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum InteractiveAdmissionFailure {
    #[error(transparent)]
    Selection(#[from] crate::WorkspaceSelectionError),
    #[error("approval does not match the admission subject or enrollment")]
    ApprovalMismatch,
    #[error("approval {id} is {standing:?}")]
    ClosedApproval {
        id: SessionApprovalId,
        standing: crate::SessionApprovalStanding,
    },
    #[error("raise answer lost. Reconcile the original workspace in Switchboard before retrying")]
    RaiseUncertain,
    #[error("register answer lost. Resume with --approval-id {0}")]
    RegisterUncertain(SessionApprovalId),
    #[error(
        "this Mac has no registered link to Central yet; check `codex-router host status` and `codex-router enrollment status`"
    )]
    CentralUnavailable,
    #[error("the session ID is not valid for Central")]
    InvalidSessionId,
    #[error("this session was started by the Router and is already registered with Central")]
    ManagedSession,
    #[error("this session is already admitted to workspace {admitted}")]
    AdmittedToOtherWorkspace { admitted: WorkspaceId },
    #[error("this session is already admitted under endpoint {admitted}")]
    AdmittedUnderOtherEndpoint { admitted: String },
    #[error(
        "Central already has a live session at this address whose secret this Mac no longer holds"
    )]
    RegisteredWithoutLocalCredential,
    #[error("Central ended this session; an ended session is never admitted again")]
    AddressEnded,
    #[error("Central refused the registration: {0:?}")]
    Refused(RegisterSessionRefusal),
    #[error("{0}")]
    ApprovalRefused(AdmissionApprovalRefused),
    #[error("Central refused the registration")]
    CentralRefused,
    #[error("the session key in the Keychain is unavailable")]
    KeyUnavailable,
    #[error("the stored session credential could not be opened")]
    CredentialUnreadable,
    #[error(
        "the session credential could not be saved; run the same admission again with the same --approval-id to recover it"
    )]
    CredentialNotSaved,
    #[error("local session storage failed")]
    Store,
}

/// The stored interactive credentials, split by whether they belong to this Mac's active
/// enrollment.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct StoredInteractiveSessions {
    /// Credentials under the active enrollment: the only ones that can prove anything.
    pub active: Vec<AdmittedInteractiveSession>,
    /// Credentials from an earlier enrollment, or all of them while the active enrollment
    /// cannot be read.
    pub outside_active_enrollment: Vec<SessionRef>,
}

/// Registers, stores and proves interactive sessions through `credentials.sqlite`.
#[derive(Clone)]
pub struct InteractiveSessionCredentials {
    pub(crate) calls: CentralWorkPort,
    custody: KeychainDataKeyCustody,
    credentials: Arc<Mutex<CredentialsStore>>,
    /// Held weakly: the Host proves at shutdown that nothing else owns provider storage.
    managed_sessions: Option<std::sync::Weak<Mutex<ProviderOperationStore>>>,
    session_header: Option<Arc<dyn crate::SessionHeaderRecorder>>,
    pub(crate) clock: Arc<dyn RuntimeClock>,
    /// Set once a reload has required a bearer for every stored interactive credential.
    /// Until then no interactive credential answers a local binding or a Central proof.
    proofs_open: Arc<AtomicBool>,
    pub(crate) reload_wake: Arc<tokio::sync::Notify>,
}

impl InteractiveSessionCredentials {
    pub fn new(
        calls: CentralWorkPort,
        custody: KeychainDataKeyCustody,
        credentials: Arc<Mutex<CredentialsStore>>,
        managed_sessions: Option<Arc<Mutex<ProviderOperationStore>>>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            calls,
            custody,
            credentials,
            managed_sessions: managed_sessions.as_ref().map(Arc::downgrade),
            session_header: None,
            clock,
            proofs_open: Arc::new(AtomicBool::new(false)),
            reload_wake: Arc::default(),
        }
    }

    #[must_use]
    pub fn with_session_header_recorder(
        mut self,
        recorder: Arc<dyn crate::SessionHeaderRecorder>,
    ) -> Self {
        self.session_header = Some(recorder);
        self
    }

    /// Ask the Mac owner to allow one full-access create or elevation (D119, P1).
    pub(crate) async fn request_full_access(
        &self,
        input: &crate::FullAccessApprovalInput,
    ) -> Result<crate::SessionApprovalSummary, crate::SessionApprovalCallRefusal> {
        let deadline = self.clock.monotonic_now().after(crate::CALL_BUDGET);
        crate::session_approval_status::request_full_access(&self.calls, deadline, input).await
    }

    /// Read one of this Mac's session approvals as it stands now.
    pub(crate) async fn check_session_approval(
        &self,
        approval_id: &str,
    ) -> Result<crate::SessionApprovalSummary, crate::SessionApprovalCallRefusal> {
        let deadline = self.clock.monotonic_now().after(crate::CALL_BUDGET);
        crate::session_approval_status::check_session_approval(&self.calls, deadline, approval_id)
            .await
    }

    /// Whether a reload has required a bearer for every stored interactive credential.
    #[must_use]
    pub fn interactive_proofs_open(&self) -> bool {
        self.proofs_open.load(Ordering::Acquire)
    }

    /// Lets interactive credentials prove; called only after a complete bearer reload.
    pub(crate) fn open_interactive_proofs(&self) {
        self.proofs_open.store(true, Ordering::Release);
    }

    /// Confirms an admitted chat or registers a new chat once the owner has
    /// approved it. Only a successful registration stores a sealed secret.
    ///
    /// The caller serializes admissions; [`crate::InteractiveSessionAdmissionService`] holds
    /// one lock across this and the token binding. A credential that already belongs to the
    /// enrollment stored for this Mac is confirmed without Central, so re-admission works
    /// while the link is down; only a new admission needs the live link.
    #[cfg(test)]
    pub(crate) async fn admit(
        &self,
        request: InteractiveAdmissionRequest,
    ) -> Result<InteractiveAdmissionStep, InteractiveAdmissionFailure> {
        self.admit_bound(request, None, None).await
    }

    pub(crate) async fn admit_bound(
        &self,
        request: InteractiveAdmissionRequest,
        expected: Option<&crate::AdmissionSelection>,
        queue: Option<&crate::pending_admission_queue::PendingAdmissionQueue>,
    ) -> Result<InteractiveAdmissionStep, InteractiveAdmissionFailure> {
        let agent_session_id =
            workspace_ids::SessionId::try_from(String::from(request.session.session_id.clone()))
                .map_err(|_| InteractiveAdmissionFailure::InvalidSessionId)?;
        if self.is_managed(&request.session).await? {
            return Err(InteractiveAdmissionFailure::ManagedSession);
        }
        if let Some(approval_id) = request.approval_id.as_ref() {
            let link = self
                .calls
                .registered_link()
                .map_err(|r| crate::machine_workspace_read::link_error(r.status))?;
            if expected.is_some_and(|selection| !selection.matches(link.enrollment())) {
                return Err(InteractiveAdmissionFailure::ApprovalMismatch);
            }
            let approval = self
                .read_admission_card(
                    &link,
                    approval_id,
                    &agent_session_id,
                    request.harness,
                    Some(&request.workspace_id),
                )
                .await?;
            let standing = crate::SessionApprovalSummary::from(&approval).standing;
            match standing {
                crate::SessionApprovalStanding::Pending => {
                    let pending = PendingInteractiveAdmission {
                        approval_id: approval.approval_id,
                        session: request.session,
                        workspace_id: approval.workspace_id,
                        harness: request.harness,
                        expires_at: approval.expires_at,
                    };
                    if let Some(queue) = queue {
                        queue
                            .enqueue(
                                pending.for_enrollment(&agent_session_id, link.enrollment()),
                                self.clock.utc_now(),
                            )
                            .await;
                    }
                    return Ok(InteractiveAdmissionStep::PendingApproval(pending));
                }
                crate::SessionApprovalStanding::Approved | crate::SessionApprovalStanding::Used => {
                }
                _ => {
                    return Err(InteractiveAdmissionFailure::ClosedApproval {
                        id: approval.approval_id,
                        standing,
                    });
                }
            }
        }
        let existing = self
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_agent_session_id(&agent_session_id)
            .await
            .map_err(|_| InteractiveAdmissionFailure::Store)?;
        if let Some(existing) = &existing
            && let Some(enrollment) = self.active_enrollment().await?
            && credential_uses_enrollment(existing, &enrollment)
        {
            if expected.is_some_and(|selection| !selection.matches(&enrollment)) {
                return Err(InteractiveAdmissionFailure::ApprovalMismatch);
            }
            return self
                .confirm_existing(&request, existing)
                .await
                .map(InteractiveAdmissionStep::Admitted);
        }
        let link = self
            .calls
            .registered_link()
            .map_err(|r| crate::machine_workspace_read::link_error(r.status))?;
        if expected.is_some_and(|s| {
            !s.matches(link.enrollment())
                || s.choice.workspace_source == crate::WorkspaceSource::ExistingAdmission
        }) {
            return Err(InteractiveAdmissionFailure::ApprovalMismatch);
        }
        if let Some(existing) = existing {
            if credential_uses_enrollment(&existing, link.enrollment()) {
                return self
                    .confirm_existing(&request, &existing)
                    .await
                    .map(InteractiveAdmissionStep::Admitted);
            }
            // A credential from an earlier enrollment can never prove anything again.
            let _deleted = self
                .credentials
                .lock()
                .await
                .delete_session_credential(&existing.central_session_id)
                .await;
        }
        let approval_id = match request.approval_id.clone() {
            Some(id) => id,
            None => match self
                .request_admission_approval(&link, &request, &agent_session_id)
                .await?
            {
                AdmissionApprovalLookup::Pending(pending) => {
                    if let Some(queue) = queue {
                        queue
                            .enqueue(
                                pending.for_enrollment(&agent_session_id, link.enrollment()),
                                self.clock.utc_now(),
                            )
                            .await;
                    }
                    return Ok(InteractiveAdmissionStep::PendingApproval(pending));
                }
                AdmissionApprovalLookup::Approved(id) => id,
            },
        };
        let sealer = SessionSecretSealer::load(&self.custody)
            .await
            .map_err(|_| InteractiveAdmissionFailure::KeyUnavailable)?;
        let (central_session_id, secret) = self
            .register_with_recovery(&link, &request, &agent_session_id, approval_id)
            .await?;
        self.save_credential(
            &link,
            &request,
            &agent_session_id,
            &central_session_id,
            &sealer,
            &secret,
        )
        .await?;
        if let Some(recorder) = &self.session_header {
            crate::session_header_port::record_header(
                recorder.as_ref(),
                &request.session,
                &central_session_id,
                &request.workspace_id,
            )
            .await;
        }
        Ok(InteractiveAdmissionStep::Admitted(
            AdmittedInteractiveSession {
                session: request.session,
                machine_id: link.enrollment().machine_id.clone(),
                central_session_id,
                workspace_id: request.workspace_id,
                harness: request.harness,
                disposition: InteractiveAdmissionDisposition::Registered,
            },
        ))
    }

    /// Every stored interactive credential, split by whether it belongs to this Mac's
    /// active enrollment. A store that cannot be read, or a row that cannot be decoded,
    /// answers an error: the caller then leaves every interactive proof refused.
    pub async fn stored_interactive_sessions(
        &self,
    ) -> Result<StoredInteractiveSessions, InteractiveAdmissionFailure> {
        let rows = self
            .credentials
            .lock()
            .await
            .complete_session_credentials()
            .await
            .map_err(|_| InteractiveAdmissionFailure::Store)?;
        let enrollment = self.active_enrollment().await?;
        let mut stored = StoredInteractiveSessions::default();
        for row in rows {
            // A row with no valid Router address can never prove: every proof path needs one.
            let Some(session) = stored_session_ref(&row) else {
                continue;
            };
            if self.is_managed(&session).await? {
                continue;
            }
            if enrollment
                .as_ref()
                .is_some_and(|enrollment| credential_uses_enrollment(&row, enrollment))
            {
                stored.active.push(AdmittedInteractiveSession {
                    session,
                    machine_id: row.machine_id,
                    central_session_id: row.central_session_id,
                    workspace_id: row.workspace_id,
                    harness: InteractiveHarness::from_stored(row.agent_program),
                    disposition: InteractiveAdmissionDisposition::AlreadyAdmitted,
                });
            } else {
                stored.outside_active_enrollment.push(session);
            }
        }
        Ok(stored)
    }

    async fn confirm_existing(
        &self,
        request: &InteractiveAdmissionRequest,
        existing: &StoredSessionCredential,
    ) -> Result<AdmittedInteractiveSession, InteractiveAdmissionFailure> {
        if InteractiveHarness::from_stored(existing.agent_program) != request.harness
            || existing.endpoint_service_id
                != String::from(request.session.endpoint.service_id.clone())
            || existing.endpoint_id != String::from(request.session.endpoint.endpoint_id.clone())
        {
            return Err(InteractiveAdmissionFailure::AdmittedUnderOtherEndpoint {
                admitted: existing.endpoint_id.clone(),
            });
        }
        if existing.workspace_id != request.workspace_id {
            return Err(InteractiveAdmissionFailure::AdmittedToOtherWorkspace {
                admitted: existing.workspace_id.clone(),
            });
        }
        match self.unseal(existing).await {
            Ok(_) => {}
            Err(SecretStoreError::KeyUnavailable | SecretStoreError::Filesystem { .. }) => {
                return Err(InteractiveAdmissionFailure::KeyUnavailable);
            }
            Err(_) => return Err(InteractiveAdmissionFailure::CredentialUnreadable),
        }
        Ok(AdmittedInteractiveSession {
            session: request.session.clone(),
            machine_id: existing.machine_id.clone(),
            central_session_id: existing.central_session_id.clone(),
            workspace_id: existing.workspace_id.clone(),
            harness: InteractiveHarness::from_stored(existing.agent_program),
            disposition: InteractiveAdmissionDisposition::AlreadyAdmitted,
        })
    }

    async fn save_credential(
        &self,
        link: &RegisteredWorkLink,
        request: &InteractiveAdmissionRequest,
        agent_session_id: &workspace_ids::SessionId,
        central_session_id: &CentralSessionId,
        sealer: &SessionSecretSealer,
        secret: &fleet_identity_protocol::SessionSecret,
    ) -> Result<(), InteractiveAdmissionFailure> {
        let enrollment = link.enrollment();
        let context = SessionSecretContext::new(
            enrollment.machine_id.as_str(),
            enrollment.enrollment_id.as_str(),
            agent_session_id.as_str(),
            central_session_id.as_str(),
        )
        .map_err(|_| InteractiveAdmissionFailure::Store)?;
        let sealed = SessionSecret::copy_from(secret.expose_secret())
            .and_then(|secret| sealer.seal(&context, &secret).ok())
            .ok_or(InteractiveAdmissionFailure::KeyUnavailable)?;
        let write = SessionCredentialWrite::new(
            central_session_id.clone(),
            enrollment.machine_id.clone(),
            enrollment.organization_id.as_str().to_owned(),
            enrollment.enrollment_id.as_str().to_owned(),
            request.workspace_id.clone(),
            request.harness.stored(),
            String::from(request.session.endpoint.service_id.clone()),
            String::from(request.session.endpoint.endpoint_id.clone()),
            agent_session_id.clone(),
            sealed,
        )
        .map_err(|_| InteractiveAdmissionFailure::Store)?;
        let mut credentials = self.credentials.lock().await;
        let now_ms = self.clock.utc_now().timestamp_millis();
        match credentials.save_session_credential(&write, now_ms).await {
            Ok(()) => Ok(()),
            Err(SessionCredentialStoreError::Collision) => {
                Err(InteractiveAdmissionFailure::CredentialNotSaved)
            }
            Err(_) => match credentials
                .reopen_session_credential_by_central_id(central_session_id)
                .await
            {
                Ok(Some(saved)) if saved.sealed_secret() == write.sealed_secret() => Ok(()),
                // Central keeps the secret unconfirmed; the next admission rotates it.
                _ => Err(InteractiveAdmissionFailure::CredentialNotSaved),
            },
        }
    }

    async fn unseal(
        &self,
        credential: &StoredSessionCredential,
    ) -> Result<fleet_identity_protocol::SessionSecret, SecretStoreError> {
        let context = SessionSecretContext::new(
            credential.machine_id.as_str(),
            &credential.enrollment_id,
            credential.agent_session_id.as_str(),
            credential.central_session_id.as_str(),
        )
        .map_err(|_| SecretStoreError::InvalidCredentialEncoding)?;
        let sealer = SessionSecretSealer::load(&self.custody).await?;
        let secret = sealer.open(&context, credential.sealed_secret())?;
        fleet_identity_protocol::SessionSecret::try_from(secret.expose_secret().to_owned())
            .map_err(|_| SecretStoreError::InvalidCredentialEncoding)
    }

    /// A session with any Router-launched provider registration row is managed, not
    /// interactive, whatever state that row is in.
    pub(crate) async fn local_choice(
        &self,
        session: &SessionRef,
        harness: InteractiveHarness,
        explicit: Option<&WorkspaceId>,
    ) -> Result<Option<crate::AdmissionSelection>, InteractiveAdmissionFailure> {
        if self.is_managed(session).await? {
            return Err(InteractiveAdmissionFailure::ManagedSession);
        }
        let id = workspace_ids::SessionId::try_from(String::from(session.session_id.clone()))
            .map_err(|_| InteractiveAdmissionFailure::InvalidSessionId)?;
        let Some(existing) = self
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_agent_session_id(&id)
            .await
            .map_err(|_| InteractiveAdmissionFailure::Store)?
        else {
            return Ok(None);
        };
        let Some(active) = self.active_enrollment().await? else {
            return Ok(None);
        };
        if !credential_uses_enrollment(&existing, &active) {
            return Ok(None);
        }
        let request = InteractiveAdmissionRequest {
            session: session.clone(),
            harness,
            workspace_id: explicit
                .cloned()
                .unwrap_or_else(|| existing.workspace_id.clone()),
            approval_id: None,
        };
        self.confirm_existing(&request, &existing).await?;
        Ok(Some(crate::AdmissionSelection::new(
            &active,
            crate::ResolvedWorkspace {
                workspace_id: existing.workspace_id,
                workspace_source: crate::WorkspaceSource::ExistingAdmission,
            },
        )))
    }

    async fn is_managed(&self, session: &SessionRef) -> Result<bool, InteractiveAdmissionFailure> {
        let Some(store) = &self.managed_sessions else {
            return Ok(false);
        };
        // Provider storage is gone only while the Host shuts down; answer nothing then.
        let store = store.upgrade().ok_or(InteractiveAdmissionFailure::Store)?;
        store
            .lock()
            .await
            .provider_registration_state(session)
            .await
            .map(|state| state.is_some())
            .map_err(|_| InteractiveAdmissionFailure::Store)
    }

    /// Whether this Mac holds an admitted interactive credential for `session_id`, under
    /// any enrollment. Admission keeps a session bearer-required while any is held.
    pub async fn holds_credential(
        &self,
        session_id: &workspace_ids::SessionId,
    ) -> Result<bool, InteractiveAdmissionFailure> {
        self.credential_for(session_id)
            .await
            .map(|credential| credential.is_some())
            .map_err(|_| InteractiveAdmissionFailure::Store)
    }

    /// Whether `session_id` is an interactive session admitted under this Mac's active
    /// enrollment: the only credentials the recipient directory counts as a session on this
    /// Mac. A managed session, a credential from an earlier enrollment, or any credential
    /// while no enrollment is active answers `false`.
    pub async fn holds_active_credential(
        &self,
        session_id: &workspace_ids::SessionId,
    ) -> Result<bool, InteractiveAdmissionFailure> {
        Ok(self
            .active_interactive_credential(session_id)
            .await?
            .is_some())
    }

    /// Return the saved state only for an admitted chat in the current enrollment.
    /// A corrupt credential must not be confused with an absent session.
    pub async fn session_desired_state_by_id(
        &self,
        session_id: &workspace_ids::SessionId,
    ) -> Result<
        Option<switchboard_session_store_contracts::SessionDesiredState>,
        crate::RegistrationFailure,
    > {
        let Some(row) = self
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_agent_session_id(session_id)
            .await
            .map_err(|_| crate::RegistrationFailure::Store)?
        else {
            return Ok(None);
        };
        let Some(enrollment) = self
            .active_enrollment()
            .await
            .map_err(|_| crate::RegistrationFailure::Store)?
        else {
            return Ok(None);
        };
        if !credential_uses_enrollment(&row, &enrollment)
            || !self
                .is_interactive(&row)
                .await
                .map_err(|()| crate::RegistrationFailure::Store)?
        {
            return Ok(None);
        }
        Ok(Some(credential_state(row.desired_state)))
    }

    /// Return the admitted endpoint only for this machine and its active enrollment.
    pub async fn active_interactive_endpoint(
        &self,
        session: &workspace_ids::SessionRef,
    ) -> Result<Option<fleet_identity_protocol::HarnessKind>, InteractiveAdmissionFailure> {
        let Some(row) = self
            .active_interactive_credential(&session.session_id)
            .await?
        else {
            return Ok(None);
        };
        let harness = InteractiveHarness::from_stored(row.agent_program);
        if row.machine_id != session.machine_id || row.endpoint_id != harness.endpoint_id() {
            return Err(InteractiveAdmissionFailure::Store);
        }
        Ok(Some(harness.harness_kind()))
    }

    /// Classify only an exact endpoint on this machine's active enrollment.
    pub async fn local_session_kind(
        &self,
        session: &workspace_ids::SessionRef,
        harness: InteractiveHarness,
    ) -> Result<LocalSessionKind, InteractiveAdmissionFailure> {
        let Some(row) = self
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_agent_session_id(&session.session_id)
            .await
            .map_err(|_| InteractiveAdmissionFailure::Store)?
        else {
            return Ok(LocalSessionKind::NotKnown);
        };
        let Some(active) = self.active_enrollment().await? else {
            return Ok(LocalSessionKind::NotKnown);
        };
        if !credential_uses_enrollment(&row, &active)
            || row.machine_id != session.machine_id
            || row.agent_program != harness.stored()
            || row.endpoint_id != harness.endpoint_id()
        {
            return Ok(LocalSessionKind::NotKnown);
        }
        let target = stored_session_ref(&row).ok_or(InteractiveAdmissionFailure::Store)?;
        Ok(if self.is_managed(&target).await? {
            LocalSessionKind::Managed
        } else {
            LocalSessionKind::InteractiveAdmitted
        })
    }

    /// Check the local machine and harness against the same credential that passed
    /// the active enrollment and interactive ownership checks.
    pub async fn is_admitted_interactive_session(
        &self,
        session: &workspace_ids::SessionRef,
        harness: InteractiveHarness,
    ) -> Result<bool, InteractiveAdmissionFailure> {
        Ok(self.local_session_kind(session, harness).await?
            == LocalSessionKind::InteractiveAdmitted)
    }

    async fn active_interactive_credential(
        &self,
        session_id: &workspace_ids::SessionId,
    ) -> Result<Option<StoredSessionCredential>, InteractiveAdmissionFailure> {
        let Some(credential) = self
            .credential_for(session_id)
            .await
            .map_err(|_| InteractiveAdmissionFailure::Store)?
        else {
            return Ok(None);
        };
        let Some(enrollment) = self.active_enrollment().await? else {
            return Ok(None);
        };
        if !credential_uses_enrollment(&credential, &enrollment) {
            return Ok(None);
        }
        let interactive = self
            .is_interactive(&credential)
            .await
            .map_err(|()| InteractiveAdmissionFailure::Store)?;
        Ok(interactive.then_some(credential))
    }

    pub(super) async fn active_enrollment(
        &self,
    ) -> Result<Option<switchboard_message_system::WorkLinkEnrollment>, InteractiveAdmissionFailure>
    {
        if let Some(enrollment) = self.calls.current_local_enrollment().await {
            return Ok(Some(enrollment));
        }
        if !self.calls.allows_durable_enrollment_fallback() {
            return Ok(None);
        }
        let stored = self
            .credentials
            .lock()
            .await
            .read_any_enrollment_metadata()
            .await
            .map_err(|_| InteractiveAdmissionFailure::Store)?;
        let Some((
            machine_id,
            switchboard_credentials_store::StoredEnrollmentRowMetadata::Active {
                organization_id,
                enrollment_id,
                ..
            },
        )) = stored
        else {
            return Ok(None);
        };
        let organization_id = organization_id
            .try_into()
            .map_err(|_| InteractiveAdmissionFailure::Store)?;
        let enrollment_id = enrollment_id
            .try_into()
            .map_err(|_| InteractiveAdmissionFailure::Store)?;
        Ok(Some(switchboard_message_system::WorkLinkEnrollment {
            machine_id,
            organization_id,
            enrollment_id,
        }))
    }

    async fn credential_for(
        &self,
        agent_session_id: &workspace_ids::SessionId,
    ) -> Result<Option<StoredSessionCredential>, SessionCredentialStoreError> {
        match self
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_agent_session_id(agent_session_id)
            .await
        {
            Ok(found) => Ok(found),
            Err(SessionCredentialStoreError::InvalidRecord) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

pub(crate) fn credential_state(state: StoredCredentialState) -> SessionDesiredState {
    match state {
        StoredCredentialState::Open => SessionDesiredState::Open,
        StoredCredentialState::Closed { closed_at_ms } => {
            SessionDesiredState::Closed { closed_at_ms }
        }
        StoredCredentialState::Archived => SessionDesiredState::Archived,
    }
}

pub(crate) fn credential_uses_enrollment(
    credential: &StoredSessionCredential,
    enrollment: &WorkLinkEnrollment,
) -> bool {
    credential.machine_id == enrollment.machine_id
        && credential.organization_id == enrollment.organization_id.as_str()
        && credential.enrollment_id == enrollment.enrollment_id.as_str()
}

/// The Router address an interactive credential row was admitted under.
pub(crate) fn stored_session_ref(credential: &StoredSessionCredential) -> Option<SessionRef> {
    Some(SessionRef {
        endpoint: collaboration_protocol::EndpointRef {
            service_id: credential.endpoint_service_id.clone().try_into().ok()?,
            endpoint_id: credential.endpoint_id.clone().try_into().ok()?,
        },
        session_id: credential
            .agent_session_id
            .as_str()
            .to_owned()
            .try_into()
            .ok()?,
    })
}

#[cfg(test)]
#[path = "interactive_session_credentials_test.rs"]
mod tests;
