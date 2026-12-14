//! A person ends a machine's enrollment over their admitted person link.

use fleet_identity_protocol::{EnrollmentId, OrganizationId};
use fleet_rpc::{IndependentReplyRpc, Rpc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;
use workspace_ids::RequestId;

pub struct RevokeOrganizationMachineEnrollmentRpc;

impl IndependentReplyRpc for RevokeOrganizationMachineEnrollmentRpc {}

impl Rpc for RevokeOrganizationMachineEnrollmentRpc {
    type Target = OrganizationId;
    type Request = RevokeOrganizationMachineEnrollment;
    type Reply = RevokeOrganizationMachineEnrollmentResult;
}

/// The UUIDv7 operation id is recorded as the revocation's proof request.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct RevokeOrganizationMachineEnrollment {
    pub operation_id: RequestId,
    pub enrollment_id: EnrollmentId,
}

impl<'de> Deserialize<'de> for RevokeOrganizationMachineEnrollment {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Fields {
            operation_id: RequestId,
            enrollment_id: EnrollmentId,
        }
        let Fields {
            operation_id,
            enrollment_id,
        } = approval_request_protocol::decode_named_map(input)?;
        Ok(Self {
            operation_id,
            enrollment_id,
        })
    }
}

/// `AlreadyEnded` answers a repeat after a revocation, or an enrollment that
/// lapsed, expired or was superseded.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "result", rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum RevokeOrganizationMachineEnrollmentResult {
    Revoked {},
    NotFound {},
    AlreadyEnded {},
    Refused {
        reason: RevokeOrganizationMachineEnrollmentRefusal,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum RevokeOrganizationMachineEnrollmentRefusal {
    NotPermitted {},
    SecondFactorRequired { within_seconds: NonZeroU32 },
}
