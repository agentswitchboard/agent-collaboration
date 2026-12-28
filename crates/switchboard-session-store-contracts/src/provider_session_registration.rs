use collaboration_protocol::SessionRef;
use serde::{Deserialize, Serialize};
use workspace_ids::{CentralSessionId, MachineId, WorkspaceId};

#[path = "provider_registration_facts.rs"]
mod facts;

pub use facts::{
    ManagedEndpoint, RegistrationEnrollmentId, RegistrationOrganizationId, StoredEndCause,
    StoredHarness, StoredSessionKind, StoredSessionSettlement, StoredSessionTime,
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderRegistrationAttachment {
    pub machine_id: MachineId,
    pub organization_id: RegistrationOrganizationId,
    pub enrollment_id: RegistrationEnrollmentId,
    pub workspace_id: WorkspaceId,
}

/// The creator's identity is durable. Its presented secret is loaded from
/// the creator's registered row when making the actual call.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProviderRegistrationCreator {
    RouterOperator,
    Session {
        central_session_id: CentralSessionId,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderRegistrationLaunch {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub central_grant_origin: bool,
    pub agent_program: StoredHarness,
    pub session_kind: StoredSessionKind,
    pub creator: ProviderRegistrationCreator,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderSessionBinding {
    pub central_session_id: CentralSessionId,
}

impl ProviderSessionBinding {
    #[must_use]
    pub fn new(central_session_id: CentralSessionId) -> Self {
        Self { central_session_id }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderSessionEnding {
    /// Central never bound the address, or refused without settling it.
    Unbound,
    /// The enrollment ended before this Mac received an individual settlement.
    EnrollmentEnded {
        central_session_id: CentralSessionId,
    },
    Settled {
        central_session_id: CentralSessionId,
        settlement: StoredSessionSettlement,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderRegistrationState {
    Legacy,
    Launched {
        attachment: ProviderRegistrationAttachment,
        launch: ProviderRegistrationLaunch,
    },
    Registered {
        attachment: ProviderRegistrationAttachment,
        binding: ProviderSessionBinding,
    },
    Ended {
        attachment: ProviderRegistrationAttachment,
        ending: ProviderSessionEnding,
    },
}

#[derive(Eq, PartialEq)]
pub struct ReadableProviderRegistration {
    pub target: SessionRef,
    pub attachment: ProviderRegistrationAttachment,
    pub binding: ProviderSessionBinding,
}

/// The current read decision for a durable registered row.
pub enum ProviderRegistrationRead {
    /// The attachment is known, but the current scope has withheld its sealed secret.
    Withheld(ProviderRegistrationAttachment),
    Readable(ReadableProviderRegistration),
}

impl ProviderRegistrationRead {
    pub fn attachment(&self) -> &ProviderRegistrationAttachment {
        match self {
            Self::Withheld(attachment) => attachment,
            Self::Readable(registration) => &registration.attachment,
        }
    }
}
