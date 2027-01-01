//! Universal encrypted session credential types keyed by `CentralSessionId`.

use std::fmt;
use uuid::{Uuid, Variant};
use workspace_ids::{CentralSessionId, MachineId, SessionId, WorkspaceId};

#[derive(Debug, thiserror::Error)]
pub enum SessionCredentialStoreError {
    #[error("session credential record is invalid")]
    InvalidRecord,
    #[error("session credential already exists or collides with another session")]
    Collision,
    #[error(
        "session credential attachment generation {incoming} is stale compared to stored generation {current}"
    )]
    StaleAttachmentGeneration { current: i64, incoming: i64 },
    #[error("archived credentials cannot be reopened")]
    TransitionConflict,
    #[error("session credential was not found")]
    NotFound,
    #[error("session credential database operation failed")]
    Database(#[from] sqlx::Error),
}

/// Harness tag stored on each universal `session_credentials` row.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum StoredCredentialHarness {
    Codex,
    Claude,
    Cursor,
    Antigravity,
}

impl StoredCredentialHarness {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Cursor => "cursor",
            Self::Antigravity => "antigravity",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, SessionCredentialStoreError> {
        match raw {
            "codex" => Ok(Self::Codex),
            "claude" => Ok(Self::Claude),
            "cursor" => Ok(Self::Cursor),
            "antigravity" => Ok(Self::Antigravity),
            _ => Err(SessionCredentialStoreError::InvalidRecord),
        }
    }
}

/// Validated immutable write input for inserting or upserting an encrypted session credential.
#[derive(Clone, Eq, PartialEq)]
pub struct SessionCredentialWrite {
    central_session_id: CentralSessionId,
    machine_id: MachineId,
    organization_id: String,
    enrollment_id: String,
    workspace_id: WorkspaceId,
    agent_program: StoredCredentialHarness,
    endpoint_service_id: String,
    endpoint_id: String,
    agent_session_id: SessionId,
    secret_sealed: Vec<u8>,
    attachment_generation: i64,
}

impl SessionCredentialWrite {
    #[expect(
        clippy::too_many_arguments,
        reason = "Each field is an explicit validated column on the universal session_credentials row."
    )]
    pub fn new(
        central_session_id: CentralSessionId,
        machine_id: MachineId,
        organization_id: String,
        enrollment_id: String,
        workspace_id: WorkspaceId,
        agent_program: StoredCredentialHarness,
        endpoint_service_id: String,
        endpoint_id: String,
        agent_session_id: SessionId,
        secret_sealed: Vec<u8>,
    ) -> Result<Self, SessionCredentialStoreError> {
        validate_uuidv7(&organization_id)?;
        validate_uuidv7(&enrollment_id)?;
        validate_non_empty(&endpoint_service_id)?;
        validate_non_empty(&endpoint_id)?;
        if secret_sealed.is_empty() {
            return Err(SessionCredentialStoreError::InvalidRecord);
        }
        Ok(Self {
            central_session_id,
            machine_id,
            organization_id,
            enrollment_id,
            workspace_id,
            agent_program,
            endpoint_service_id,
            endpoint_id,
            agent_session_id,
            secret_sealed,
            attachment_generation: 1,
        })
    }

    pub fn with_attachment_generation(
        mut self,
        attachment_generation: i64,
    ) -> Result<Self, SessionCredentialStoreError> {
        if attachment_generation < 1 {
            return Err(SessionCredentialStoreError::InvalidRecord);
        }
        self.attachment_generation = attachment_generation;
        Ok(self)
    }

    #[must_use]
    pub fn central_session_id(&self) -> &CentralSessionId {
        &self.central_session_id
    }

    #[must_use]
    pub fn machine_id(&self) -> &MachineId {
        &self.machine_id
    }

    #[must_use]
    pub fn organization_id(&self) -> &str {
        &self.organization_id
    }

    #[must_use]
    pub fn enrollment_id(&self) -> &str {
        &self.enrollment_id
    }

    #[must_use]
    pub fn workspace_id(&self) -> &WorkspaceId {
        &self.workspace_id
    }

    #[must_use]
    pub const fn agent_program(&self) -> StoredCredentialHarness {
        self.agent_program
    }

    #[must_use]
    pub fn endpoint_service_id(&self) -> &str {
        &self.endpoint_service_id
    }

    #[must_use]
    pub fn endpoint_id(&self) -> &str {
        &self.endpoint_id
    }

    #[must_use]
    pub fn agent_session_id(&self) -> &SessionId {
        &self.agent_session_id
    }

    #[must_use]
    pub fn sealed_secret(&self) -> &[u8] {
        &self.secret_sealed
    }

    #[must_use]
    pub const fn attachment_generation(&self) -> i64 {
        self.attachment_generation
    }

    pub(crate) fn matches_stored_record(&self, stored: &StoredSessionCredential) -> bool {
        stored.central_session_id == self.central_session_id
            && stored.machine_id == self.machine_id
            && stored.organization_id == self.organization_id
            && stored.enrollment_id == self.enrollment_id
            && stored.workspace_id == self.workspace_id
            && stored.agent_program == self.agent_program
            && stored.endpoint_service_id == self.endpoint_service_id
            && stored.endpoint_id == self.endpoint_id
            && stored.agent_session_id == self.agent_session_id
            && stored.sealed_secret() == self.sealed_secret()
    }

    pub(crate) fn matches_attachment_identity(&self, stored: &StoredSessionCredential) -> bool {
        stored.central_session_id == self.central_session_id
            && stored.machine_id == self.machine_id
            && stored.organization_id == self.organization_id
            && stored.enrollment_id == self.enrollment_id
            && stored.workspace_id == self.workspace_id
            && stored.agent_program == self.agent_program
            && stored.endpoint_service_id == self.endpoint_service_id
            && stored.endpoint_id == self.endpoint_id
            && stored.agent_session_id == self.agent_session_id
    }
}

impl fmt::Debug for SessionCredentialWrite {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionCredentialWrite")
            .field("central_session_id", &self.central_session_id)
            .field("machine_id", &self.machine_id)
            .field("agent_program", &self.agent_program)
            .field("agent_session_id", &self.agent_session_id)
            .field("attachment_generation", &self.attachment_generation)
            .finish_non_exhaustive()
    }
}

/// The durable state of an interactive session without a provider record.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum StoredCredentialState {
    Open,
    Closed { closed_at_ms: i64 },
    Archived,
}

impl StoredCredentialState {
    pub(crate) fn decode(
        tag: &str,
        closed_at_ms: Option<i64>,
    ) -> Result<Self, SessionCredentialStoreError> {
        match (tag, closed_at_ms) {
            ("open", None) => Ok(Self::Open),
            ("closed", Some(closed_at_ms)) if closed_at_ms >= 0 => {
                Ok(Self::Closed { closed_at_ms })
            }
            ("archived", None) => Ok(Self::Archived),
            _ => Err(SessionCredentialStoreError::InvalidRecord),
        }
    }
}

/// Decoded session credential row from `credentials.sqlite`.
#[derive(Clone, Eq, PartialEq)]
pub struct StoredSessionCredential {
    pub desired_state: StoredCredentialState,
    pub central_session_id: CentralSessionId,
    pub machine_id: MachineId,
    pub organization_id: String,
    pub enrollment_id: String,
    pub workspace_id: WorkspaceId,
    pub agent_program: StoredCredentialHarness,
    pub endpoint_service_id: String,
    pub endpoint_id: String,
    pub agent_session_id: SessionId,
    secret_sealed: Vec<u8>,
    pub attachment_generation: i64,
    pub secret_generation: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(sqlx::FromRow)]
pub(crate) struct CredentialRow {
    pub(crate) central_session_id: String,
    pub(crate) machine_id: String,
    pub(crate) organization_id: String,
    pub(crate) enrollment_id: String,
    pub(crate) workspace_id: String,
    pub(crate) agent_program: String,
    pub(crate) endpoint_service_id: String,
    pub(crate) endpoint_id: String,
    pub(crate) agent_session_id: String,
    pub(crate) secret_sealed: Vec<u8>,
    pub(crate) attachment_generation: i64,
    pub(crate) secret_generation: i64,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
    pub(crate) desired_state: String,
    pub(crate) closed_at_ms: Option<i64>,
}

impl CredentialRow {
    pub(crate) fn decode(self) -> Result<StoredSessionCredential, SessionCredentialStoreError> {
        let Self {
            central_session_id,
            machine_id,
            organization_id,
            enrollment_id,
            workspace_id,
            agent_program,
            endpoint_service_id,
            endpoint_id,
            agent_session_id,
            secret_sealed,
            attachment_generation,
            secret_generation,
            created_at,
            updated_at,
            desired_state,
            closed_at_ms,
        } = self;
        let invalid = |_| SessionCredentialStoreError::InvalidRecord;
        validate_uuidv7(&organization_id)?;
        validate_uuidv7(&enrollment_id)?;
        validate_non_empty(&endpoint_service_id)?;
        validate_non_empty(&endpoint_id)?;
        if secret_sealed.is_empty()
            || attachment_generation < 1
            || secret_generation < 1
            || created_at < 0
            || updated_at < 0
        {
            return Err(SessionCredentialStoreError::InvalidRecord);
        }
        Ok(StoredSessionCredential {
            desired_state: StoredCredentialState::decode(&desired_state, closed_at_ms)?,
            central_session_id: CentralSessionId::try_from(central_session_id).map_err(invalid)?,
            machine_id: machine_id.parse().map_err(invalid)?,
            organization_id,
            enrollment_id,
            workspace_id: workspace_id.parse().map_err(invalid)?,
            agent_program: StoredCredentialHarness::parse(&agent_program)?,
            endpoint_service_id,
            endpoint_id,
            agent_session_id: SessionId::try_from(agent_session_id)
                .map_err(|_| SessionCredentialStoreError::InvalidRecord)?,
            secret_sealed,
            attachment_generation,
            secret_generation,
            created_at,
            updated_at,
        })
    }
}

impl StoredSessionCredential {
    #[must_use]
    pub fn sealed_secret(&self) -> &[u8] {
        &self.secret_sealed
    }
}

impl fmt::Debug for StoredSessionCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoredSessionCredential")
            .field("central_session_id", &self.central_session_id)
            .field("machine_id", &self.machine_id)
            .field("agent_program", &self.agent_program)
            .field("agent_session_id", &self.agent_session_id)
            .field("attachment_generation", &self.attachment_generation)
            .field("secret_generation", &self.secret_generation)
            .finish_non_exhaustive()
    }
}

pub(crate) fn validate_uuidv7(value: &str) -> Result<(), SessionCredentialStoreError> {
    let parsed = Uuid::parse_str(value).map_err(|_| SessionCredentialStoreError::InvalidRecord)?;
    if parsed.get_version_num() != 7
        || parsed.get_variant() != Variant::RFC4122
        || parsed.hyphenated().to_string() != value
    {
        return Err(SessionCredentialStoreError::InvalidRecord);
    }
    Ok(())
}

fn validate_non_empty(value: &str) -> Result<(), SessionCredentialStoreError> {
    if value.trim().is_empty() {
        return Err(SessionCredentialStoreError::InvalidRecord);
    }
    Ok(())
}
