#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Caller admission and dispatch for the parent-session approval tools (`approvals/DEL-15`).
//! The transport has already required a verified Hop 1 caller; this family admits that
//! session on this Mac, fixes each write's operation id (minting a UUIDv7 from the injected
//! clock when the caller sent none), and hands the call to the approval unit.

use router_clock::RuntimeClock;
use std::sync::Arc;
use switchboard_coordination_ports::{
    approval_tools::{
        AdmittedLocalSession, ApprovalCoordinationPort, ApprovalDecideArguments,
        ApprovalListArguments, ApprovalOperationId, ApprovalPassOnArguments, ApprovalReadArguments,
        ApprovalToolRefusal, DecideApprovalAsSessionReply, ListApprovalsForSessionReply,
        PassOnApprovalReply, ReadApprovalForSessionReply, SessionId,
    },
    message_tools::MessageToolRefusal,
};

use super::message_operations::MessageCallerAdmission;

struct ApprovalServices {
    admission: Arc<dyn MessageCallerAdmission>,
    port: Arc<dyn ApprovalCoordinationPort>,
    clock: Arc<dyn RuntimeClock>,
}

#[derive(Clone, Default)]
pub struct ApprovalOperations(Option<Arc<ApprovalServices>>);

impl ApprovalOperations {
    pub fn new(
        admission: Arc<dyn MessageCallerAdmission>,
        port: Arc<dyn ApprovalCoordinationPort>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self(Some(Arc::new(ApprovalServices {
            admission,
            port,
            clock,
        })))
    }

    fn services(&self) -> Result<&ApprovalServices, ApprovalToolRefusal> {
        self.0.as_deref().ok_or(ApprovalToolRefusal::NoCentralLink)
    }

    pub async fn admit_caller(
        &self,
        reported: Option<SessionId>,
    ) -> Result<AdmittedLocalSession, ApprovalToolRefusal> {
        let services = self.services()?;
        services.port.check_available()?;
        services
            .admission
            .admit(reported)
            .await
            .map_err(admission_refusal)
    }

    /// The caller's own id, or one UUIDv7 minted now from the injected clock.
    fn operation_id(
        &self,
        supplied: Option<&ApprovalOperationId>,
    ) -> Result<ApprovalOperationId, ApprovalToolRefusal> {
        if let Some(id) = supplied {
            return Ok(id.clone());
        }
        super::request_id_mint::mint_request_id(self.services()?.clock.as_ref())
            .and_then(|id| ApprovalOperationId::try_from(id.as_str().to_owned()).ok())
            .ok_or(ApprovalToolRefusal::OperationIdUnavailable)
    }

    pub async fn list(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ApprovalListArguments,
    ) -> Result<ListApprovalsForSessionReply, ApprovalToolRefusal> {
        self.services()?.port.list(caller, arguments.cursor).await
    }

    pub async fn read(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ApprovalReadArguments,
    ) -> Result<ReadApprovalForSessionReply, ApprovalToolRefusal> {
        self.services()?
            .port
            .read(caller, arguments.request_id)
            .await
    }

    pub async fn decide(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ApprovalDecideArguments,
    ) -> Result<DecideApprovalAsSessionReply, ApprovalToolRefusal> {
        let operation_id = self.operation_id(arguments.operation_id.as_ref())?;
        let call = arguments.into_call(|| operation_id);
        self.services()?.port.decide(caller, call).await
    }

    pub async fn pass_on(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ApprovalPassOnArguments,
    ) -> Result<PassOnApprovalReply, ApprovalToolRefusal> {
        let operation_id = self.operation_id(arguments.operation_id.as_ref())?;
        let call = arguments.into_call(|| operation_id);
        self.services()?.port.pass_on(caller, call).await
    }
}

fn admission_refusal(refusal: MessageToolRefusal) -> ApprovalToolRefusal {
    match refusal {
        MessageToolRefusal::InvalidCaller => ApprovalToolRefusal::InvalidCaller,
        MessageToolRefusal::Caller(reason) => ApprovalToolRefusal::Caller(reason),
        MessageToolRefusal::Front(reason) => ApprovalToolRefusal::Front(reason),
        MessageToolRefusal::NoMessageLink => ApprovalToolRefusal::NoCentralLink,
        MessageToolRefusal::TransportUnavailable
        | MessageToolRefusal::InboxUnavailable
        | MessageToolRefusal::ReadAnswerLost => ApprovalToolRefusal::TransportUnavailable,
        MessageToolRefusal::InvalidAddress
        | MessageToolRefusal::RouterServiceIdAddress
        | MessageToolRefusal::InvalidBody
        | MessageToolRefusal::InvalidRequestId
        | MessageToolRefusal::InvalidArguments
        | MessageToolRefusal::InvalidInboxLimit => ApprovalToolRefusal::InvalidArguments,
        MessageToolRefusal::RequestIdUnavailable => ApprovalToolRefusal::OperationIdUnavailable,
        MessageToolRefusal::UnexpectedReply
        | MessageToolRefusal::Submission(_)
        | MessageToolRefusal::Recorded(_) => ApprovalToolRefusal::UnexpectedReply,
    }
}

#[cfg(test)]
#[path = "approval_operations_test.rs"]
mod tests;
