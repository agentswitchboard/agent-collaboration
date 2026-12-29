//! Central approval commands and the retained decision fingerprint.

use approval_request_protocol::{Answer, ApprovalRequestId, canonical_json, decode_named_map};
pub use approval_request_protocol::{
    ApprovalDecideReply, ApprovalInvalidReason, ApprovalListFilter, ApprovalListReply,
    ApprovalReadReply,
};
use fleet_identity_protocol::OrganizationId;
use serde::{Deserialize, Deserializer, Serialize};
use workspace_ids::{CentralSessionId, RequestId};

use crate::person_proof::{PersonRequestRefusal, sha256_url};

macro_rules! named_record {
    (struct $name:ident [$($serde_rules:tt)*] {
        $($(#[$field_annotation:meta])* $vis:vis $field:ident: $ty:ty $(=> $reader:literal)?),+ $(,)?
    }) => {
        #[derive(Clone, Debug, Eq, PartialEq, Serialize)]
        #[serde($($serde_rules)*)]
        pub struct $name { $($(#[$field_annotation])* $vis $field: $ty),+ }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
                #[derive(Deserialize)]
                #[serde($($serde_rules)*)]
                struct Fields { $($(#[serde(deserialize_with = $reader)])? $field: $ty),+ }

                let Fields { $($field),+ } = decode_named_map(input)?;
                Ok(Self { $($field),+ })
            }
        }
    };
}

pub use central_link_protocol::person_link_rpc::{
    APPROVAL_PAGE_BODY_BUDGET_BYTES, DEFAULT_PERSON_APPROVAL_PAGE_LIMIT,
    MAX_PERSON_APPROVAL_PAGE_LIMIT, PersonApprovalPageLimit,
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalListRequest {
    pub organization: OrganizationId,
    pub filter: ApprovalListFilter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<ApprovalRequestId>,
    /// Lists only requests raised by this provider session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<CentralSessionId>,
    #[serde(default)]
    pub limit: PersonApprovalPageLimit,
}

impl<'de> Deserialize<'de> for ApprovalListRequest {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Fields {
            organization: OrganizationId,
            filter: ApprovalListFilter,
            #[serde(default)]
            cursor: Option<ApprovalRequestId>,
            #[serde(default)]
            session_id: Option<CentralSessionId>,
            #[serde(default)]
            limit: PersonApprovalPageLimit,
        }
        let fields: Fields = decode_named_map(input)?;
        Ok(Self {
            organization: fields.organization,
            filter: fields.filter,
            cursor: fields.cursor,
            session_id: fields.session_id,
            limit: fields.limit,
        })
    }
}

named_record! {
    struct ApprovalReadRequest [rename_all = "camelCase", deny_unknown_fields] {
        pub organization: OrganizationId,
        pub request_id: ApprovalRequestId,
    }
}

named_record! {
    struct ApprovalDecideRequest [rename_all = "camelCase", deny_unknown_fields] {
        pub organization: OrganizationId,
        pub request_id: ApprovalRequestId,
        pub operation_id: RequestId,
        pub answer: Answer,
    }
}

pub type ApprovalLeaseListRequest = central_link_protocol::person_link_rpc::ListApprovalLeases;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "operation", content = "request", rename_all = "camelCase")]
pub enum ApprovalLeaseOperation {
    Grant(approval_request_protocol::GrantApprovalLeaseRequest),
    Revoke(approval_request_protocol::RevokeApprovalLeaseRequest),
    List(ApprovalLeaseListRequest),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalLeaseCommand {
    pub organization: OrganizationId,
    pub operation: ApprovalLeaseOperation,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApprovalPersonOperation {
    Lease(ApprovalLeaseCommand),
    List(ApprovalListRequest),
    Read(ApprovalReadRequest),
    Decide(ApprovalDecideRequest),
}

impl ApprovalPersonOperation {
    #[must_use]
    pub const fn organization(&self) -> &OrganizationId {
        match self {
            Self::Lease(request) => &request.organization,
            Self::List(request) => &request.organization,
            Self::Read(request) => &request.organization,
            Self::Decide(request) => &request.organization,
        }
    }
}

impl ApprovalLeaseCommand {
    #[must_use]
    pub const fn operation_id(&self) -> Option<&RequestId> {
        match &self.operation {
            ApprovalLeaseOperation::Grant(request) => Some(&request.operation_id),
            ApprovalLeaseOperation::Revoke(request) => Some(&request.operation_id),
            ApprovalLeaseOperation::List(_) => None,
        }
    }

    pub fn intent_digest(&self) -> Result<String, PersonRequestRefusal> {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        use sha2::{Digest, Sha512};

        let intent = serde_json::to_value(("approvalLease", &self.organization, &self.operation))
            .map_err(|_| PersonRequestRefusal::OperationBody)?;
        let canonical = canonical_json(&intent).map_err(|_| PersonRequestRefusal::OperationBody)?;
        Ok(URL_SAFE_NO_PAD.encode(Sha512::digest(canonical.as_bytes())))
    }
}

impl ApprovalDecideRequest {
    pub fn intent_digest(&self) -> Result<String, PersonRequestRefusal> {
        Ok(sha256_url(self.canonical_intent()?.as_bytes()))
    }

    fn canonical_intent(&self) -> Result<String, PersonRequestRefusal> {
        let intent = ApprovalIntent {
            operation: "ApprovalDecide",
            v: 1,
            organization: &self.organization,
            target: &self.request_id,
            operation_id: &self.operation_id,
            params: ApprovalDecideIntentParams {
                answer: &self.answer,
            },
        };
        let json = serde_json::to_value(intent).map_err(|_| PersonRequestRefusal::OperationBody)?;
        canonical_json(&json).map_err(|_| PersonRequestRefusal::OperationBody)
    }
}

/// The operation log stores a hash of these canonical bytes.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ApprovalIntent<'request> {
    operation: &'static str,
    v: u8,
    organization: &'request OrganizationId,
    target: &'request ApprovalRequestId,
    operation_id: &'request RequestId,
    params: ApprovalDecideIntentParams<'request>,
}

#[derive(Serialize)]
struct ApprovalDecideIntentParams<'request> {
    answer: &'request Answer,
}

#[cfg(test)]
#[path = "approval_person_commands_test.rs"]
mod tests;
