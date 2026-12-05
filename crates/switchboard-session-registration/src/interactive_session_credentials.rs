//! Central registration and session proof for interactive sessions the Router did not launch.
//!
//! An interactive chat (Antigravity, Claude Code, Codex or Cursor opened directly by the
//! owner) has no row in `provider-operations.sqlite`. `codex-router session admit` registers
//! it with Central as a `RouterOperator`-created ordinary session and keeps its sealed secret
//! in `credentials.sqlite`. Every lookup here refuses a session that has a managed provider
//! registration, so a Router-launched session keeps its own custody path.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use central_link_protocol::session_lifecycle_rpc::RegisterFleetSessionRpc;
use codex_router_secret_store::{
    data_key_custody::KeychainDataKeyCustody,
    model::SecretStoreError,
    session_secret_sealer::{SessionSecret, SessionSecretContext, SessionSecretSealer},
};
use collaboration_protocol::SessionRef;
use fleet_identity_protocol::{
    HarnessKind, RegisterFleetSession, RegisterFleetSessionReply, RegisterMode,
    RegisterSessionRefusal, SessionCreator, SessionKind,
};
use router_clock::RuntimeClock;
use switchboard_credentials_store::{
    CredentialsStore, SessionCredentialStoreError, SessionCredentialWrite, StoredCredentialHarness,
    StoredSessionCredential,
};
use switchboard_message_system::{
    CentralWorkOutcome, CentralWorkPort, RegisteredWorkLink, WorkLinkEnrollment,
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use workspace_ids::{CentralSessionId, WorkspaceId};

use crate::CALL_BUDGET;

mod interactive_proof;

/// The harnesses whose directly opened chats can be admitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum InteractiveHarness {
    Antigravity,
    Claude,
    Codex,
    Cursor,
}

/// A harness name that is not one of the four admissible harnesses.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("unknown harness {0:?}: use antigravity, claude, codex or cursor")]
pub struct UnknownInteractiveHarness(pub String);

impl InteractiveHarness {
    pub const ALL: [Self; 4] = [Self::Antigravity, Self::Claude, Self::Codex, Self::Cursor];

    pub fn parse(raw: &str) -> Result<Self, UnknownInteractiveHarness> {
        Self::ALL
            .into_iter()
            .find(|harness| harness.as_str() == raw)
            .ok_or_else(|| UnknownInteractiveHarness(raw.to_owned()))
    }

    /// The wire and CLI spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
        }
    }

    /// The Router endpoint the harness's sessions are addressed under.
    #[must_use]
    pub const fn endpoint_id(self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity-local",
            Self::Claude => "claude-local",
            Self::Codex => "codex-local",
            Self::Cursor => "cursor-local",
        }
    }

    const fn harness_kind(self) -> HarnessKind {
        match self {
            Self::Antigravity => HarnessKind::Antigravity,
            Self::Claude => HarnessKind::Claude,
            Self::Codex => HarnessKind::Codex,
            Self::Cursor => HarnessKind::Cursor,
        }
    }

    const fn stored(self) -> StoredCredentialHarness {
        match self {
            Self::Antigravity => StoredCredentialHarness::Antigravity,
            Self::Claude => StoredCredentialHarness::Claude,
            Self::Codex => StoredCredentialHarness::Codex,
            Self::Cursor => StoredCredentialHarness::Cursor,
        }
    }

    const fn from_stored(stored: StoredCredentialHarness) -> Self {
        match stored {
            StoredCredentialHarness::Antigravity => Self::Antigravity,
            StoredCredentialHarness::Claude => Self::Claude,
            StoredCredentialHarness::Codex => Self::Codex,
            StoredCredentialHarness::Cursor => Self::Cursor,
        }
    }
}

/// One admission request after its fields were validated at the operator boundary.
#[derive(Clone, Debug)]
pub struct InteractiveAdmissionRequest {
    pub session: SessionRef,
    pub workspace_id: WorkspaceId,
    pub harness: InteractiveHarness,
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
    pub central_session_id: CentralSessionId,
    pub workspace_id: WorkspaceId,
    pub harness: InteractiveHarness,
    pub disposition: InteractiveAdmissionDisposition,
}

/// Why an interactive session was not admitted.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum InteractiveAdmissionFailure {
    #[error("this Mac has no registered link to Central yet; check `codex-router central status`")]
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
    #[error("Central refused the registration")]
    CentralRefused,
    #[error("the session key in the Keychain is unavailable")]
    KeyUnavailable,
    #[error("the stored session credential could not be opened")]
    CredentialUnreadable,
    #[error("the session credential could not be saved; run the admission again")]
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
    calls: CentralWorkPort,
    custody: KeychainDataKeyCustody,
    credentials: Arc<Mutex<CredentialsStore>>,
    /// Held weakly: the Host proves at shutdown that nothing else owns provider storage.
    managed_sessions: Option<std::sync::Weak<Mutex<ProviderOperationStore>>>,
    clock: Arc<dyn RuntimeClock>,
    /// Set once a reload has required a bearer for every stored interactive credential.
    /// Until then no interactive credential answers a local binding or a Central proof.
    proofs_open: Arc<AtomicBool>,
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
            clock,
            proofs_open: Arc::new(AtomicBool::new(false)),
        }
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

    /// Registers `request.session` with Central (or confirms it is already admitted) and
    /// keeps its sealed secret in `credentials.sqlite`.
    ///
    /// The caller serializes admissions; [`crate::InteractiveSessionAdmissionService`] holds
    /// one lock across this and the token binding. A credential that already belongs to the
    /// enrollment stored for this Mac is confirmed without Central, so re-admission works
    /// while the link is down; only a new registration needs the live link.
    pub(crate) async fn admit(
        &self,
        request: InteractiveAdmissionRequest,
    ) -> Result<AdmittedInteractiveSession, InteractiveAdmissionFailure> {
        let agent_session_id =
            workspace_ids::SessionId::try_from(String::from(request.session.session_id.clone()))
                .map_err(|_| InteractiveAdmissionFailure::InvalidSessionId)?;
        if self.is_managed(&request.session).await? {
            return Err(InteractiveAdmissionFailure::ManagedSession);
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
            return self.confirm_existing(&request, existing).await;
        }
        let link = self
            .calls
            .registered_link()
            .map_err(|_| InteractiveAdmissionFailure::CentralUnavailable)?;
        if let Some(existing) = existing {
            if credential_uses_enrollment(&existing, link.enrollment()) {
                return self.confirm_existing(&request, &existing).await;
            }
            // A credential from an earlier enrollment can never prove anything again.
            let _deleted = self
                .credentials
                .lock()
                .await
                .delete_session_credential(&existing.central_session_id)
                .await;
        }
        let sealer = SessionSecretSealer::load(&self.custody)
            .await
            .map_err(|_| InteractiveAdmissionFailure::KeyUnavailable)?;
        let (central_session_id, secret) =
            self.register(&link, &request, &agent_session_id).await?;
        self.save_credential(
            &link,
            &request,
            &agent_session_id,
            &central_session_id,
            &sealer,
            &secret,
        )
        .await?;
        Ok(AdmittedInteractiveSession {
            session: request.session,
            central_session_id,
            workspace_id: request.workspace_id,
            harness: request.harness,
            disposition: InteractiveAdmissionDisposition::Registered,
        })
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
            .list_session_credentials()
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
        if existing.endpoint_service_id != String::from(request.session.endpoint.service_id.clone())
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
            central_session_id: existing.central_session_id.clone(),
            workspace_id: existing.workspace_id.clone(),
            harness: InteractiveHarness::from_stored(existing.agent_program),
            disposition: InteractiveAdmissionDisposition::AlreadyAdmitted,
        })
    }

    async fn register(
        &self,
        link: &RegisteredWorkLink,
        request: &InteractiveAdmissionRequest,
        agent_session_id: &workspace_ids::SessionId,
    ) -> Result<
        (CentralSessionId, fleet_identity_protocol::SessionSecret),
        InteractiveAdmissionFailure,
    > {
        let mut mode = RegisterMode::Initial {};
        loop {
            let recovering = matches!(mode, RegisterMode::CrashRecovery {});
            let outcome = self
                .calls
                .call_on::<RegisterFleetSessionRpc>(
                    link,
                    link.enrollment().organization_id.clone(),
                    RegisterFleetSession {
                        agent_session_id: agent_session_id.clone(),
                        workspace_id: Some(request.workspace_id.clone()),
                        agent_program: request.harness.harness_kind(),
                        session_kind: SessionKind::Ordinary {},
                        creator: SessionCreator::RouterOperator {},
                        mode: mode.clone(),
                    },
                    self.clock.monotonic_now().after(CALL_BUDGET),
                )
                .await;
            match outcome {
                CentralWorkOutcome::Answered(RegisterFleetSessionReply::Registered {
                    central_session_id,
                    address,
                    secret,
                }) if address.machine_id == link.enrollment().machine_id
                    && &address.session_id == agent_session_id =>
                {
                    return Ok((central_session_id, secret));
                }
                // An earlier admission that never saved its credential, or an answer that
                // was lost, left an unused secret: Central rotates exactly that one (D95).
                CentralWorkOutcome::Answered(RegisterFleetSessionReply::AlreadyRegistered {})
                | CentralWorkOutcome::AnswerLost(_)
                    if !recovering =>
                {
                    mode = RegisterMode::CrashRecovery {};
                }
                CentralWorkOutcome::Answered(RegisterFleetSessionReply::AlreadyRegistered {}) => {
                    return Err(InteractiveAdmissionFailure::RegisteredWithoutLocalCredential);
                }
                CentralWorkOutcome::Answered(RegisterFleetSessionReply::AddressEnded {}) => {
                    return Err(InteractiveAdmissionFailure::AddressEnded);
                }
                CentralWorkOutcome::Answered(RegisterFleetSessionReply::Refused { reason }) => {
                    return Err(InteractiveAdmissionFailure::Refused(reason));
                }
                CentralWorkOutcome::Answered(_) | CentralWorkOutcome::RefusedByCentral(_) => {
                    return Err(InteractiveAdmissionFailure::CentralRefused);
                }
                CentralWorkOutcome::AnswerLost(_)
                | CentralWorkOutcome::RefusedByLink(_)
                | CentralWorkOutcome::NotReached(_) => {
                    return Err(InteractiveAdmissionFailure::CentralUnavailable);
                }
            }
        }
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
        let Some(credential) = self
            .credential_for(session_id)
            .await
            .map_err(|_| InteractiveAdmissionFailure::Store)?
        else {
            return Ok(false);
        };
        let Some(enrollment) = self.active_enrollment().await? else {
            return Ok(false);
        };
        if !credential_uses_enrollment(&credential, &enrollment) {
            return Ok(false);
        }
        self.is_interactive(&credential)
            .await
            .map_err(|()| InteractiveAdmissionFailure::Store)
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

fn credential_uses_enrollment(
    credential: &StoredSessionCredential,
    enrollment: &WorkLinkEnrollment,
) -> bool {
    credential.machine_id == enrollment.machine_id
        && credential.organization_id == enrollment.organization_id.as_str()
        && credential.enrollment_id == enrollment.enrollment_id.as_str()
}

/// The Router address an interactive credential row was admitted under.
fn stored_session_ref(credential: &StoredSessionCredential) -> Option<SessionRef> {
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
