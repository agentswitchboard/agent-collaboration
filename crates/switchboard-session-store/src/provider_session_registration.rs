//! Durable registration on the provider session row. Only the launch phase
//! retains Register inputs, and only the registered phase holds a secret.

use crate::provider_operation_store::OneStatementWrite;
use crate::{ProviderOperationStore, ProviderOperationStoreError, ProviderSessionRecord};
use collaboration_protocol::{ProviderKind, SessionRef};
use fleet_identity_protocol::{
    EnrollmentId, HarnessKind, OrganizationId, SessionKind, SessionSettlement,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::fmt;
use workspace_ids::{CentralSessionId, MachineId, WorkspaceId};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderRegistrationAttachment {
    pub machine_id: MachineId,
    pub organization_id: OrganizationId,
    pub enrollment_id: EnrollmentId,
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
    pub agent_program: HarnessKind,
    pub session_kind: SessionKind,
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
    Settled {
        central_session_id: CentralSessionId,
        settlement: SessionSettlement,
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

fn encode_json(value: &impl Serialize) -> Result<String, ProviderOperationStoreError> {
    serde_json::to_string(value).map_err(|_| ProviderOperationStoreError::InvalidRecord)
}

fn decode_central_id(value: String) -> Result<CentralSessionId, ProviderOperationStoreError> {
    CentralSessionId::try_from(value).map_err(|_| ProviderOperationStoreError::InvalidRecord)
}

impl StoredProviderRegistration {
    pub(crate) fn allows_session_read(
        self,
        target: &SessionRef,
    ) -> Result<bool, ProviderOperationStoreError> {
        Ok(matches!(
            self.decode(target)?,
            ProviderRegistrationState::Legacy | ProviderRegistrationState::Registered { .. }
        ))
    }

    fn decode(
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

impl ProviderRegistrationLaunch {
    fn validate_target(&self, target: &SessionRef) -> Result<(), ProviderOperationStoreError> {
        let endpoint = String::from(target.endpoint.endpoint_id.clone());
        let provider = ProviderKind::from_canonical_endpoint_id(&endpoint);
        if matches!(
            (&self.agent_program, provider),
            (HarnessKind::Claude, Some(ProviderKind::ClaudeCode))
                | (HarnessKind::Cursor, Some(ProviderKind::Cursor))
        ) {
            Ok(())
        } else {
            Err(ProviderOperationStoreError::InvalidRecord)
        }
    }
}

impl ProviderOperationStore {
    pub async fn record_provider_launch(
        &mut self,
        record: &ProviderSessionRecord,
        attachment: &ProviderRegistrationAttachment,
        launch: &ProviderRegistrationLaunch,
    ) -> Result<(), ProviderOperationStoreError> {
        record.validate()?;
        launch.validate_target(&record.target)?;
        let service_id = String::from(record.target.endpoint.service_id.clone());
        let endpoint_id = String::from(record.target.endpoint.endpoint_id.clone());
        let agent_session_id = String::from(record.target.session_id.clone());
        let working_directory = String::from(record.working_directory.clone());
        let policy = encode_json(&record.requested_policy)?;
        let creator = encode_json(&record.created_by)?;
        let approver = encode_json(&record.approver)?;
        let resume = record.resume.encode()?;
        let attachment = encode_json(attachment)?;
        let launch = encode_json(launch)?;
        let inserted = sqlx::query!(
            "INSERT INTO provider_session_records (
                target_service_id,target_endpoint_id,target_session_id,
                working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms,
                requested_mode,work_roots_json,scratch_folder,
                registration_phase,registration_attachment_json,registration_launch_json
             ) SELECT ?,?,?,?,?,?,?,?,?,?,?,'launched',?,?
             WHERE NOT EXISTS (
                SELECT 1 FROM provider_session_records WHERE target_session_id=?
             )",
            service_id,
            endpoint_id,
            agent_session_id,
            working_directory,
            policy,
            creator,
            approver,
            record.updated_at_ms,
            resume.requested_mode,
            resume.work_roots_json,
            resume.scratch_folder,
            attachment,
            launch,
            agent_session_id,
        )
        .execute_as_transaction(self)
        .await?;
        if inserted.rows_affected() == 0 {
            return Err(ProviderOperationStoreError::SessionIdCollision);
        }
        Ok(())
    }

    pub async fn provider_registration_state(
        &mut self,
        target: &SessionRef,
    ) -> Result<Option<ProviderRegistrationState>, ProviderOperationStoreError> {
        let service_id = String::from(target.endpoint.service_id.clone());
        let endpoint_id = String::from(target.endpoint.endpoint_id.clone());
        let agent_session_id = String::from(target.session_id.clone());
        sqlx::query_as!(
            StoredProviderRegistration,
            "SELECT registration_phase,registration_attachment_json,registration_launch_json,
                    central_session_id,central_secret_sealed,central_settlement_json
             FROM provider_session_records
             WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?",
            service_id,
            endpoint_id,
            agent_session_id,
        )
        .fetch_optional(&mut self.connection)
        .await?
        .map(|stored| stored.decode(target))
        .transpose()
    }

    pub async fn save_provider_registration(
        &mut self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        binding: &ProviderSessionBinding,
        now_ms: i64,
    ) -> Result<(), ProviderOperationStoreError> {
        if now_ms < 0 {
            return Err(ProviderOperationStoreError::InvalidRecord);
        }
        let service_id = String::from(target.endpoint.service_id.clone());
        let endpoint_id = String::from(target.endpoint.endpoint_id.clone());
        let agent_session_id = String::from(target.session_id.clone());
        let attachment = encode_json(attachment)?;
        let central_id = binding.central_session_id.as_str();
        let sealed_secret = binding.sealed_secret();
        let updated = sqlx::query!(
            "UPDATE provider_session_records SET
                registration_phase='registered',registration_launch_json=NULL,
                central_session_id=?,central_secret_sealed=?,updated_at_ms=MAX(updated_at_ms,?)
             WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?
               AND registration_phase='launched' AND registration_attachment_json=?
               AND registration_launch_json IS NOT NULL AND central_session_id IS NULL
               AND central_secret_sealed IS NULL AND central_settlement_json IS NULL",
            central_id,
            sealed_secret,
            now_ms,
            service_id,
            endpoint_id,
            agent_session_id,
            attachment,
        )
        .execute_as_transaction(self)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(ProviderOperationStoreError::TransitionConflict);
        }
        Ok(())
    }

    /// Both End and EndedSince apply the same terminal transition. A late
    /// answer can neither replace the first settlement nor reopen the row.
    pub async fn settle_provider_registration(
        &mut self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        ending: &ProviderSessionEnding,
        now_ms: i64,
    ) -> Result<bool, ProviderOperationStoreError> {
        if now_ms < 0 {
            return Err(ProviderOperationStoreError::InvalidRecord);
        }
        let service_id = String::from(target.endpoint.service_id.clone());
        let endpoint_id = String::from(target.endpoint.endpoint_id.clone());
        let agent_session_id = String::from(target.session_id.clone());
        let attachment = encode_json(attachment)?;
        let (central_id, settlement) = match ending {
            ProviderSessionEnding::Unbound => (None, None),
            ProviderSessionEnding::Settled {
                central_session_id,
                settlement,
            } => (
                Some(central_session_id.as_str()),
                Some(encode_json(settlement)?),
            ),
        };
        let updated = sqlx::query!(
            "UPDATE provider_session_records SET
                registration_phase='ended',registration_launch_json=NULL,
                central_session_id=?,central_secret_sealed=NULL,central_settlement_json=?,
                updated_at_ms=MAX(updated_at_ms,?)
             WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?
               AND registration_attachment_json=?
               AND (registration_phase='launched' OR
                    (registration_phase='registered' AND central_session_id=?))",
            central_id,
            settlement,
            now_ms,
            service_id,
            endpoint_id,
            agent_session_id,
            attachment,
            central_id,
        )
        .execute_as_transaction(self)
        .await?;
        Ok(updated.rows_affected() == 1)
    }
}
