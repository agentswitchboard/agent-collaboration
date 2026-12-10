use codex_router_secret_store::{
    enrollment_row_sealer::EnrollmentRowContext, model::SecretStoreError,
};
use switchboard_credentials_store::{
    EnrollmentRowCorruption, StoredEnrollmentEnd, StoredEnrollmentRow, StoredEnrollmentRowMetadata,
    StoredInvalidEnrollmentReason,
};
use switchboard_machine_enrollment::{
    BindingGeneration, EnrollmentContext, EnrollmentEnd, EnrollmentKey, EnrollmentMetadata,
    InvalidReason, MachineId, SignInDeployment,
};

/// The worker decodes a stored row into the witness used by its locked snapshot comparison.
#[derive(Clone, Eq, PartialEq)]
pub(crate) enum EnrollmentSnapshot {
    Empty,
    Active {
        key: EnrollmentKey,
        deployment: SignInDeployment,
        generation: BindingGeneration,
        owner_person_id: Option<switchboard_machine_enrollment::PersonId>,
        sealed: Vec<u8>,
    },
    Ended {
        key: EnrollmentKey,
        deployment: SignInDeployment,
        generation: BindingGeneration,
        why: EnrollmentEnd,
    },
}

impl EnrollmentSnapshot {
    pub(crate) fn from_row(
        row: StoredEnrollmentRow,
        machine_id: &MachineId,
    ) -> Result<Self, EnrollmentRowCorruption> {
        match row {
            StoredEnrollmentRow::Empty => Ok(Self::Empty),
            StoredEnrollmentRow::Active {
                generation,
                organization_id,
                deployment,
                enrollment_id,
                owner_person_id,
                sealed,
            } => {
                let key = enrollment_key(machine_id, &organization_id, &enrollment_id)?;
                let deployment = deployment_origin(&deployment)?;
                Ok(Self::Active {
                    key,
                    deployment,
                    generation: binding_generation(generation)?,
                    owner_person_id,
                    sealed,
                })
            }
            StoredEnrollmentRow::Ended {
                generation,
                organization_id,
                deployment,
                enrollment_id,
                why,
            } => Ok(Self::Ended {
                key: enrollment_key(machine_id, &organization_id, &enrollment_id)?,
                deployment: deployment_origin(&deployment)?,
                generation: binding_generation(generation)?,
                why: enrollment_end(why),
            }),
        }
    }

    pub(crate) fn key(&self) -> Option<&EnrollmentKey> {
        match self {
            Self::Empty => None,
            Self::Active { key, .. } | Self::Ended { key, .. } => Some(key),
        }
    }

    pub(crate) fn generation(&self) -> BindingGeneration {
        match self {
            Self::Empty => BindingGeneration::EMPTY,
            Self::Active { generation, .. } | Self::Ended { generation, .. } => *generation,
        }
    }

    pub(crate) fn matches_scope(&self, context: &EnrollmentContext) -> bool {
        match self {
            Self::Empty => true,
            Self::Active {
                key, deployment, ..
            }
            | Self::Ended {
                key, deployment, ..
            } => context.matches_scope(key.organization_id, deployment),
        }
    }
}

pub(crate) fn enrollment_metadata(
    row: StoredEnrollmentRowMetadata,
    machine_id: &MachineId,
) -> Result<EnrollmentMetadata, EnrollmentRowCorruption> {
    match row {
        StoredEnrollmentRowMetadata::Empty => Ok(EnrollmentMetadata::Empty),
        // The status view names the enrollment, not who enrolled it.
        StoredEnrollmentRowMetadata::Active {
            generation,
            organization_id,
            deployment,
            enrollment_id,
            owner_person_id: _,
        } => Ok(EnrollmentMetadata::Active {
            key: enrollment_key(machine_id, &organization_id, &enrollment_id)?,
            deployment: deployment_origin(&deployment)?,
            generation: binding_generation(generation)?,
        }),
        StoredEnrollmentRowMetadata::Ended {
            generation,
            organization_id,
            deployment,
            enrollment_id,
            why,
        } => {
            deployment_origin(&deployment)?;
            Ok(EnrollmentMetadata::Ended {
                key: enrollment_key(machine_id, &organization_id, &enrollment_id)?,
                why: enrollment_end(why),
                generation: binding_generation(generation)?,
            })
        }
    }
}

fn enrollment_key(
    machine_id: &MachineId,
    organization_id: &str,
    enrollment_id: &str,
) -> Result<EnrollmentKey, EnrollmentRowCorruption> {
    Ok(EnrollmentKey {
        machine_id: machine_id.clone(),
        organization_id: organization_id
            .parse()
            .map_err(|_| EnrollmentRowCorruption::EnrollmentId)?,
        enrollment_id: enrollment_id
            .parse()
            .map_err(|_| EnrollmentRowCorruption::EnrollmentId)?,
    })
}

fn deployment_origin(text: &str) -> Result<SignInDeployment, EnrollmentRowCorruption> {
    let deployment = SignInDeployment::new(
        text.parse()
            .map_err(|_| EnrollmentRowCorruption::Deployment)?,
    )
    .map_err(|_| EnrollmentRowCorruption::Deployment)?;
    if deployment.origin().as_str() != text {
        return Err(EnrollmentRowCorruption::Deployment);
    }
    Ok(deployment)
}

fn binding_generation(generation: i64) -> Result<BindingGeneration, EnrollmentRowCorruption> {
    u64::try_from(generation)
        .ok()
        .and_then(BindingGeneration::from_persisted)
        .ok_or(EnrollmentRowCorruption::Generation)
}

pub(crate) fn seal_context(
    key: &EnrollmentKey,
    deployment: &SignInDeployment,
    generation: BindingGeneration,
) -> Result<EnrollmentRowContext, SecretStoreError> {
    EnrollmentRowContext::new(
        key.machine_id.as_str(),
        &key.organization_id.to_string(),
        &key.enrollment_id.to_string(),
        deployment.origin().as_str(),
        generation.get(),
    )
}

pub(crate) const fn stored_end(why: EnrollmentEnd) -> StoredEnrollmentEnd {
    match why {
        EnrollmentEnd::Denied => StoredEnrollmentEnd::Denied {},
        EnrollmentEnd::Expired => StoredEnrollmentEnd::Expired {},
        EnrollmentEnd::Invalid(reason) => StoredEnrollmentEnd::Invalid {
            reason: stored_invalid_reason(reason),
        },
        EnrollmentEnd::RefreshRefused => StoredEnrollmentEnd::RefreshRefused {},
        EnrollmentEnd::RefreshClientDisabled => StoredEnrollmentEnd::RefreshClientDisabled {},
        EnrollmentEnd::EndedByCentral => StoredEnrollmentEnd::EndedByCentral {},
        EnrollmentEnd::LocalCredentialLost => StoredEnrollmentEnd::LocalCredentialLost {},
        EnrollmentEnd::Revoked => StoredEnrollmentEnd::Revoked {},
        EnrollmentEnd::Inactive => StoredEnrollmentEnd::Inactive {},
    }
}

const fn enrollment_end(why: StoredEnrollmentEnd) -> EnrollmentEnd {
    match why {
        StoredEnrollmentEnd::Denied {} => EnrollmentEnd::Denied,
        StoredEnrollmentEnd::Expired {} => EnrollmentEnd::Expired,
        StoredEnrollmentEnd::Invalid { reason } => EnrollmentEnd::Invalid(invalid_reason(reason)),
        StoredEnrollmentEnd::RefreshRefused {} => EnrollmentEnd::RefreshRefused,
        StoredEnrollmentEnd::RefreshClientDisabled {} => EnrollmentEnd::RefreshClientDisabled,
        StoredEnrollmentEnd::EndedByCentral {} => EnrollmentEnd::EndedByCentral,
        StoredEnrollmentEnd::LocalCredentialLost {} => EnrollmentEnd::LocalCredentialLost,
        StoredEnrollmentEnd::Revoked {} => EnrollmentEnd::Revoked,
        StoredEnrollmentEnd::Inactive {} => EnrollmentEnd::Inactive,
    }
}

const fn stored_invalid_reason(reason: InvalidReason) -> StoredInvalidEnrollmentReason {
    match reason {
        InvalidReason::GrantRefused => StoredInvalidEnrollmentReason::GrantRefused,
        InvalidReason::InvalidClient => StoredInvalidEnrollmentReason::InvalidClient,
        InvalidReason::InvalidRequest => StoredInvalidEnrollmentReason::InvalidRequest,
        InvalidReason::UnknownError => StoredInvalidEnrollmentReason::UnknownError,
        InvalidReason::MalformedAnswer => StoredInvalidEnrollmentReason::MalformedAnswer,
        InvalidReason::UnexpectedStatus => StoredInvalidEnrollmentReason::UnexpectedStatus,
        InvalidReason::WrongEnrollment => StoredInvalidEnrollmentReason::WrongEnrollment,
        InvalidReason::OversizedAnswer => StoredInvalidEnrollmentReason::OversizedAnswer,
    }
}

const fn invalid_reason(reason: StoredInvalidEnrollmentReason) -> InvalidReason {
    match reason {
        StoredInvalidEnrollmentReason::GrantRefused => InvalidReason::GrantRefused,
        StoredInvalidEnrollmentReason::InvalidClient => InvalidReason::InvalidClient,
        StoredInvalidEnrollmentReason::InvalidRequest => InvalidReason::InvalidRequest,
        StoredInvalidEnrollmentReason::UnknownError => InvalidReason::UnknownError,
        StoredInvalidEnrollmentReason::MalformedAnswer => InvalidReason::MalformedAnswer,
        StoredInvalidEnrollmentReason::UnexpectedStatus => InvalidReason::UnexpectedStatus,
        StoredInvalidEnrollmentReason::WrongEnrollment => InvalidReason::WrongEnrollment,
        StoredInvalidEnrollmentReason::OversizedAnswer => InvalidReason::OversizedAnswer,
    }
}
