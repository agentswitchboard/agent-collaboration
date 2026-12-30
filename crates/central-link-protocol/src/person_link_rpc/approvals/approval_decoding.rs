use super::{
    ApprovalRequestId, DecidePersonApproval, ListPersonApprovals, PersonApprovalPageLimit,
    ReadPersonApproval, RequestId,
};
use serde::Deserialize;
use workspace_ids::CentralSessionId;
// The bodies use the same strict named-map decoding as the approval records.
impl<'de> Deserialize<'de> for ListPersonApprovals {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Fields {
            filter: approval_request_protocol::ApprovalListFilter,
            cursor: Option<ApprovalRequestId>,
            session_id: Option<CentralSessionId>,
            #[serde(default)]
            limit: PersonApprovalPageLimit,
        }
        let fields: Fields = approval_request_protocol::decode_named_map(input)?;
        Ok(Self {
            filter: fields.filter,
            cursor: fields.cursor,
            session_id: fields.session_id,
            limit: fields.limit,
        })
    }
}

impl<'de> Deserialize<'de> for ReadPersonApproval {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Fields {
            request_id: ApprovalRequestId,
        }
        let Fields { request_id } = approval_request_protocol::decode_named_map(input)?;
        Ok(Self { request_id })
    }
}

impl<'de> Deserialize<'de> for DecidePersonApproval {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Fields {
            request_id: ApprovalRequestId,
            operation_id: RequestId,
            answer: approval_request_protocol::Answer,
        }
        let Fields {
            request_id,
            operation_id,
            answer,
        } = approval_request_protocol::decode_named_map(input)?;
        Ok(Self {
            request_id,
            operation_id,
            answer,
        })
    }
}
