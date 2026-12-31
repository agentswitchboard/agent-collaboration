//! SQLite registration row decoding and read authorization.
use crate::ProviderOperationStoreError;
use collaboration_protocol::{EndpointId, EndpointRef, SessionId, SessionRef, UuidIdentity};
use serde::de::DeserializeOwned;
use switchboard_session_store_contracts::{
    ManagedEndpoint, ProviderRegistrationAttachment, ProviderRegistrationLaunch,
    ProviderRegistrationState, ProviderSessionBinding, ProviderSessionEnding, StoredEndCause,
    StoredSessionSettlement,
};
use workspace_ids::CentralSessionId;

pub(crate) type RegistrationReadScope =
    Box<dyn Fn(&SessionRef, &ProviderRegistrationAttachment) -> bool + Send + Sync>;

#[derive(sqlx::FromRow)]
pub(crate) struct StoredProviderRegistration {
    pub(crate) registration_phase: Option<String>,
    pub(crate) registration_attachment_json: Option<String>,
    pub(crate) registration_launch_json: Option<String>,
    pub(crate) central_session_id: Option<String>,
    pub(crate) central_settlement_json: Option<String>,
}

fn decode_json<Value: DeserializeOwned>(text: &str) -> Result<Value, ProviderOperationStoreError> {
    serde_json::from_str(text).map_err(|_| ProviderOperationStoreError::InvalidRecord)
}

fn decode_central_id(value: String) -> Result<CentralSessionId, ProviderOperationStoreError> {
    CentralSessionId::try_from(value).map_err(|_| ProviderOperationStoreError::InvalidRecord)
}

pub(crate) fn decode_provider_target(
    service_id: String,
    endpoint_id: String,
    session_id: String,
) -> Result<SessionRef, ProviderOperationStoreError> {
    let invalid = |_| ProviderOperationStoreError::InvalidRecord;
    Ok(SessionRef {
        endpoint: EndpointRef {
            service_id: UuidIdentity::try_from(service_id).map_err(invalid)?,
            endpoint_id: EndpointId::try_from(endpoint_id).map_err(invalid)?,
        },
        session_id: SessionId::try_from(session_id).map_err(invalid)?,
    })
}

impl StoredProviderRegistration {
    pub(crate) fn allows_session_read(
        self,
        target: &SessionRef,
        scope: Option<&RegistrationReadScope>,
    ) -> Result<bool, ProviderOperationStoreError> {
        Ok(allows_session_read(&self.decode(target)?, target, scope))
    }

    pub(crate) fn decode(
        self,
        target: &SessionRef,
    ) -> Result<ProviderRegistrationState, ProviderOperationStoreError> {
        let endpoint_id = String::from(target.endpoint.endpoint_id.clone());
        // Grok's local pin has no Central registration payload. Never decode a
        // registration for an endpoint that has no registered harness kind.
        if endpoint_id == "grok-local"
            && self.registration_phase.is_none()
            && self.registration_attachment_json.is_none()
            && self.registration_launch_json.is_none()
            && self.central_session_id.is_none()
            && self.central_settlement_json.is_none()
        {
            return Ok(ProviderRegistrationState::Legacy);
        }
        let endpoint = ManagedEndpoint::parse(&endpoint_id)
            .ok_or(ProviderOperationStoreError::InvalidRecord)?;
        match (
            self.registration_phase.as_deref(),
            self.registration_attachment_json.as_deref(),
            self.registration_launch_json.as_deref(),
            self.central_session_id,
            self.central_settlement_json.as_deref(),
        ) {
            (None, None, None, None, None) => Ok(ProviderRegistrationState::Legacy),
            (Some("launched"), Some(attachment), Some(launch), None, None) => {
                let launch: ProviderRegistrationLaunch = decode_json(launch)?;
                validate_harness(&launch, &endpoint)?;
                Ok(ProviderRegistrationState::Launched {
                    attachment: decode_json(attachment)?,
                    launch,
                })
            }
            (Some("registered"), Some(attachment), None, Some(central_id), None) => {
                Ok(ProviderRegistrationState::Registered {
                    attachment: decode_json(attachment)?,
                    binding: ProviderSessionBinding::new(decode_central_id(central_id)?),
                })
            }
            (Some("ended"), Some(attachment), None, None, None) => {
                Ok(ProviderRegistrationState::Ended {
                    attachment: decode_json(attachment)?,
                    ending: ProviderSessionEnding::Unbound,
                })
            }
            (Some("ended"), Some(attachment), None, Some(central_id), None) => {
                Ok(ProviderRegistrationState::Ended {
                    attachment: decode_json(attachment)?,
                    ending: ProviderSessionEnding::EnrollmentEnded {
                        central_session_id: decode_central_id(central_id)?,
                    },
                })
            }
            (Some("ended"), Some(attachment), None, Some(central_id), Some(settlement)) => {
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

pub(crate) fn allows_session_read(
    state: &ProviderRegistrationState,
    target: &SessionRef,
    scope: Option<&RegistrationReadScope>,
) -> bool {
    match state {
        ProviderRegistrationState::Legacy => true,
        ProviderRegistrationState::Registered { attachment, .. } => {
            scope.is_none_or(|admits| admits(target, attachment))
        }
        ProviderRegistrationState::Ended { attachment, ending } if ends_for_good(ending) => {
            scope.is_none_or(|admits| admits(target, attachment))
        }
        ProviderRegistrationState::Launched { .. } | ProviderRegistrationState::Ended { .. } => {
            false
        }
    }
}

pub(crate) fn ends_for_good(ending: &ProviderSessionEnding) -> bool {
    matches!(
        ending,
        ProviderSessionEnding::Settled {
            settlement: StoredSessionSettlement::Ended {
                cause: StoredEndCause::EndedForGood {},
                ..
            },
            ..
        }
    )
}

pub(crate) fn validate_target(
    launch: &ProviderRegistrationLaunch,
    target: &SessionRef,
) -> Result<(), ProviderOperationStoreError> {
    let endpoint_id = String::from(target.endpoint.endpoint_id.clone());
    let endpoint =
        ManagedEndpoint::parse(&endpoint_id).ok_or(ProviderOperationStoreError::InvalidRecord)?;
    validate_harness(launch, &endpoint)
}

fn validate_harness(
    launch: &ProviderRegistrationLaunch,
    endpoint: &ManagedEndpoint,
) -> Result<(), ProviderOperationStoreError> {
    if launch.agent_program == endpoint.expected_harness() {
        Ok(())
    } else {
        Err(ProviderOperationStoreError::InvalidRecord)
    }
}
