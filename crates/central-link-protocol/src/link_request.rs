use crate::{CorrelationId, MachineLinkCloseCode, ProtocolError};
use fleet_identity_protocol::SessionSecret;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use workspace_model::central_mail::{CentralMailRefusal, CentralMailRequest, CentralMailResult};
use workspace_model::{
    Caller, RefusalReason, RequestId, WorkspaceOperation, WorkspaceReply, WorkspaceRequest,
    WorkspaceResult,
};

/// The one ledger that can contain a request's retained decision.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    content = "workspaceId",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum RequestScope {
    Organization,
    Workspace(workspace_ids::WorkspaceId),
}

pub const MAX_LINK_REQUEST_BATCH_SIZE: usize = 64;

/// A nonempty bounded collection of independent writes with distinct correlations.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "Vec<LinkRequest>", into = "Vec<LinkRequest>")]
pub struct LinkRequestBatch(Vec<LinkRequest>);

impl LinkRequestBatch {
    pub fn new(requests: Vec<LinkRequest>) -> Result<Self, ProtocolError> {
        if requests.is_empty() || requests.len() > MAX_LINK_REQUEST_BATCH_SIZE {
            return Err(ProtocolError::InvalidBatch);
        }
        let mut correlations = BTreeSet::new();
        for request in &requests {
            if request.payload().write_request_id().is_none()
                || !correlations.insert(request.correlation_id())
            {
                return Err(ProtocolError::InvalidBatch);
            }
        }
        Ok(Self(requests))
    }

    #[must_use]
    pub fn requests(&self) -> &[LinkRequest] {
        &self.0
    }

    #[must_use]
    pub fn into_requests(self) -> Vec<LinkRequest> {
        self.0
    }
}

impl TryFrom<Vec<LinkRequest>> for LinkRequestBatch {
    type Error = ProtocolError;
    fn try_from(requests: Vec<LinkRequest>) -> Result<Self, Self::Error> {
        Self::new(requests)
    }
}

impl From<LinkRequestBatch> for Vec<LinkRequest> {
    fn from(batch: LinkRequestBatch) -> Self {
        batch.into_requests()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    content = "request",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum RequestPayload {
    Workspace(WorkspaceRequest),
    Mail(CentralMailRequest),
}

impl RequestPayload {
    pub fn write_request_id(&self) -> Option<&RequestId> {
        match self {
            Self::Workspace(request) => request.request_id.as_ref(),
            Self::Mail(request) => Some(&request.request_id),
        }
    }

    /// The store that can log a write, determined from its original payload.
    #[must_use]
    pub fn request_scope(&self) -> RequestScope {
        match self {
            Self::Mail(_) => RequestScope::Organization,
            Self::Workspace(request) => match request.operation {
                WorkspaceOperation::CreateWorkspace { .. }
                | WorkspaceOperation::UpdateWorkspace { .. }
                | WorkspaceOperation::ArchiveWorkspace => RequestScope::Organization,
                _ => request
                    .workspace_id
                    .clone()
                    .map_or(RequestScope::Organization, RequestScope::Workspace),
            },
        }
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        if let Self::Workspace(request) = self
            && request.operation.is_write() != request.request_id.is_some()
        {
            return Err(ProtocolError::RequestIdPolicy { field: "requestId" });
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    content = "reply",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum ReplyPayload {
    Workspace(WorkspaceReply),
    Mail(CentralMailResult),
}

impl ReplyPayload {
    #[must_use]
    pub fn central_unavailable(request: &RequestPayload) -> Self {
        match request {
            RequestPayload::Workspace(_) => Self::Workspace(WorkspaceReply {
                result: workspace_model::WorkspaceResult::CentralUnavailable,
                actors: vec![],
            }),
            RequestPayload::Mail(_) => Self::Mail(CentralMailResult::CentralUnavailable),
        }
    }

    /// Projects live authority loss into the reply that precedes the typed close.
    #[must_use]
    pub fn authority_refused(request: &RequestPayload, cause: MachineLinkCloseCode) -> Self {
        match request {
            RequestPayload::Workspace(_) => {
                Self::Workspace(Self::workspace_authority_refused(cause))
            }
            RequestPayload::Mail(_) => Self::Mail(Self::mail_authority_refused(cause)),
        }
    }

    #[must_use]
    pub fn workspace_authority_refused(cause: MachineLinkCloseCode) -> WorkspaceReply {
        WorkspaceReply {
            result: project_authority_refusal(
                cause,
                WorkspaceResult::CentralUnavailable,
                WorkspaceResult::Refused,
            ),
            actors: vec![],
        }
    }

    #[must_use]
    pub fn mail_authority_refused(cause: MachineLinkCloseCode) -> CentralMailResult {
        project_authority_refusal(cause, CentralMailResult::CentralUnavailable, |reason| {
            CentralMailResult::Refused(CentralMailRefusal::Workspace(reason))
        })
    }

    #[must_use]
    pub fn workspace_refused(request: &RequestPayload, reason: RefusalReason) -> Self {
        match request {
            RequestPayload::Workspace(_) => Self::Workspace(WorkspaceReply {
                result: WorkspaceResult::Refused(reason),
                actors: vec![],
            }),
            RequestPayload::Mail(_) => Self::Mail(CentralMailResult::Refused(
                CentralMailRefusal::Workspace(reason),
            )),
        }
    }

    pub fn matches_request(&self, request: &RequestPayload) -> bool {
        match (self, request) {
            (Self::Workspace(_), RequestPayload::Workspace(_))
            | (Self::Mail(_), RequestPayload::Mail(_)) => true,
            (Self::Workspace(_), RequestPayload::Mail(_))
            | (Self::Mail(_), RequestPayload::Workspace(_)) => false,
        }
    }
}

fn project_authority_refusal<Reply>(
    cause: MachineLinkCloseCode,
    unavailable: Reply,
    refused: impl FnOnce(RefusalReason) -> Reply,
) -> Reply {
    match cause {
        MachineLinkCloseCode::Expired => unavailable,
        MachineLinkCloseCode::Revoked | MachineLinkCloseCode::Inactive => {
            refused(RefusalReason::MachineRevoked)
        }
    }
}

/// Proof from the Mac's registered session custody, outside the durable request.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionRequestProof {
    pub central_session_id: workspace_ids::CentralSessionId,
    pub secret: SessionSecret,
}

impl SessionRequestProof {
    /// Additional bytes in a serialized request object's proof field. UUIDv7
    /// and a canonical 32-byte base64url value are fixed-width, unescaped ASCII.
    pub const JSON_MEMBER_BYTES: usize =
        br#","sessionProof":{"centralSessionId":"","secret":""}"#.len() + 36 + 43;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "RequestWire", into = "RequestWire")]
pub struct LinkRequest {
    correlation_id: CorrelationId,
    caller: Caller,
    payload: RequestPayload,
    session_proof: Option<SessionRequestProof>,
}

impl LinkRequest {
    pub fn new(
        correlation_id: CorrelationId,
        caller: Caller,
        payload: RequestPayload,
    ) -> Result<Self, ProtocolError> {
        payload.validate()?;
        Ok(Self {
            correlation_id,
            caller,
            payload,
            session_proof: None,
        })
    }
    #[must_use]
    pub fn with_session_proof(mut self, proof: SessionRequestProof) -> Self {
        self.session_proof = Some(proof);
        self
    }
    pub fn session_proof(&self) -> Option<&SessionRequestProof> {
        self.session_proof.as_ref()
    }
    pub fn correlation_id(&self) -> &CorrelationId {
        &self.correlation_id
    }
    pub fn caller(&self) -> &Caller {
        &self.caller
    }
    pub fn payload(&self) -> &RequestPayload {
        &self.payload
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RequestWire {
    correlation_id: CorrelationId,
    caller: Caller,
    payload: RequestPayload,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_proof: Option<SessionRequestProof>,
}

impl TryFrom<RequestWire> for LinkRequest {
    type Error = ProtocolError;
    fn try_from(wire: RequestWire) -> Result<Self, Self::Error> {
        let mut request = Self::new(wire.correlation_id, wire.caller, wire.payload)?;
        request.session_proof = wire.session_proof;
        Ok(request)
    }
}
impl From<LinkRequest> for RequestWire {
    fn from(request: LinkRequest) -> Self {
        Self {
            correlation_id: request.correlation_id,
            caller: request.caller,
            payload: request.payload,
            session_proof: request.session_proof,
        }
    }
}

#[cfg(test)]
#[path = "link_request_test.rs"]
mod tests;
