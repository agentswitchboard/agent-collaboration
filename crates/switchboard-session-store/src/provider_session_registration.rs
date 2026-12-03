//! Durable registration on the provider session row. Only the launch phase
//! retains Register inputs, and only the registered phase holds a secret.

use crate::ProviderOperationStoreError;
use collaboration_protocol::{ProviderKind, SessionRef};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::fmt;
use workspace_ids::{CentralSessionId, MachineId, WorkspaceId};

#[path = "provider_registration_facts.rs"]
mod facts;

pub use facts::{
    RegistrationEnrollmentId, RegistrationOrganizationId, StoredEndCause, StoredHarness,
    StoredSessionKind, StoredSessionSettlement, StoredSessionTime,
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderRegistrationAttachment {
    pub machine_id: MachineId,
    pub organization_id: RegistrationOrganizationId,
    pub enrollment_id: RegistrationEnrollmentId,
    pub workspace_id: WorkspaceId,
}

pub(crate) type RegistrationReadScope =
    Box<dyn Fn(&SessionRef, &ProviderRegistrationAttachment) -> bool + Send + Sync>;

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
    pub agent_program: StoredHarness,
    pub session_kind: StoredSessionKind,
    pub creator: ProviderRegistrationCreator,
}

#[derive(Clone, Eq, PartialEq)]
pub struct ProviderSessionBinding {
    pub central_session_id: CentralSessionId,
    sealed_secret: Vec<u8>,
}

impl ProviderSessionBinding {
    pub fn new(
        central_session_id: CentralSessionId,
        sealed_secret: Vec<u8>,
    ) -> Result<Self, ProviderOperationStoreError> {
        if sealed_secret.is_empty() {
            return Err(ProviderOperationStoreError::InvalidRecord);
        }
        Ok(Self {
            central_session_id,
            sealed_secret,
        })
    }

    #[must_use]
    pub fn sealed_secret(&self) -> &[u8] {
        &self.sealed_secret
    }
}

impl fmt::Debug for ProviderSessionBinding {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderSessionBinding")
            .field("central_session_id", &self.central_session_id)
            .finish_non_exhaustive()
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

pub(crate) struct StoredProviderRegistration {
    pub(crate) registration_phase: Option<String>,
    pub(crate) registration_attachment_json: Option<String>,
    pub(crate) registration_launch_json: Option<String>,
    pub(crate) central_session_id: Option<String>,
    pub(crate) central_secret_sealed: Option<Vec<u8>>,
    pub(crate) central_settlement_json: Option<String>,
}

fn decode_json<Value: DeserializeOwned>(text: &str) -> Result<Value, ProviderOperationStoreError> {
    serde_json::from_str(text).map_err(|_| ProviderOperationStoreError::InvalidRecord)
}

fn decode_central_id(value: String) -> Result<CentralSessionId, ProviderOperationStoreError> {
    CentralSessionId::try_from(value).map_err(|_| ProviderOperationStoreError::InvalidRecord)
}

impl StoredProviderRegistration {
    pub(crate) fn allows_session_read(
        self,
        target: &SessionRef,
        scope: Option<&RegistrationReadScope>,
    ) -> Result<bool, ProviderOperationStoreError> {
        Ok(self.decode(target)?.allows_session_read(target, scope))
    }

    pub(crate) fn decode(
        self,
        target: &SessionRef,
    ) -> Result<ProviderRegistrationState, ProviderOperationStoreError> {
        match (
            self.registration_phase.as_deref(),
            self.registration_attachment_json.as_deref(),
            self.registration_launch_json.as_deref(),
            self.central_session_id,
            self.central_secret_sealed,
            self.central_settlement_json.as_deref(),
        ) {
            (None, None, None, None, None, None) => Ok(ProviderRegistrationState::Legacy),
            (Some("launched"), Some(attachment), Some(launch), None, None, None) => {
                let launch: ProviderRegistrationLaunch = decode_json(launch)?;
                launch.validate_target(target)?;
                Ok(ProviderRegistrationState::Launched {
                    attachment: decode_json(attachment)?,
                    launch,
                })
            }
            (Some("registered"), Some(attachment), None, Some(central_id), Some(secret), None) => {
                Ok(ProviderRegistrationState::Registered {
                    attachment: decode_json(attachment)?,
                    binding: ProviderSessionBinding::new(decode_central_id(central_id)?, secret)?,
                })
            }
            (Some("ended"), Some(attachment), None, None, None, None) => {
                Ok(ProviderRegistrationState::Ended {
                    attachment: decode_json(attachment)?,
                    ending: ProviderSessionEnding::Unbound,
                })
            }
            (Some("ended"), Some(attachment), None, Some(central_id), None, None) => {
                Ok(ProviderRegistrationState::Ended {
                    attachment: decode_json(attachment)?,
                    ending: ProviderSessionEnding::EnrollmentEnded {
                        central_session_id: decode_central_id(central_id)?,
                    },
                })
            }
            (Some("ended"), Some(attachment), None, Some(central_id), None, Some(settlement)) => {
                Ok(ProviderRegistrationState::Ended {
                    attachment: decode_json(attachment)?,
                    ending: ProviderSessionEnding::Settled {
                        central_session_id: decode_central_id(central_id)?,
                        settlement: decode_json(settlement)?,
                    },
                })
            }
            _ => Err(ProviderOperationStoreError::InvalidRecord),
        }
    }
}

impl ProviderRegistrationState {
    pub(crate) fn allows_session_read(
        &self,
        target: &SessionRef,
        scope: Option<&RegistrationReadScope>,
    ) -> bool {
        match self {
            Self::Legacy => true,
            Self::Registered { attachment, .. } => {
                scope.is_none_or(|admits| admits(target, attachment))
            }
            Self::Launched { .. } | Self::Ended { .. } => false,
        }
    }
}

impl ProviderRegistrationLaunch {
    pub(crate) fn validate_target(
        &self,
        target: &SessionRef,
    ) -> Result<(), ProviderOperationStoreError> {
        let endpoint = String::from(target.endpoint.endpoint_id.clone());
        let provider = ProviderKind::from_canonical_endpoint_id(&endpoint);
        if matches!(
            (&self.agent_program, provider),
            (StoredHarness::Claude, Some(ProviderKind::ClaudeCode))
                | (StoredHarness::Cursor, Some(ProviderKind::Cursor))
        ) {
            Ok(())
        } else {
            Err(ProviderOperationStoreError::InvalidRecord)
        }
    }
}
