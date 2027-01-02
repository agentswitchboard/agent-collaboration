#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Local caller admission, write identities, and dispatch for wake tools.

use std::sync::Arc;

use router_clock::RuntimeClock;
use switchboard_coordination_ports::{
    message_tools::MessageToolRefusal,
    wake_tools::{
        AdmittedLocalSession, FirstFireAnswer, OperationId, SessionId, WakeAnswer,
        WakeCoordinationPort, WakeDeliveryChange, WakeDeliveryListArguments,
        WakeDeliveryShowArguments, WakeDeliveryWriteArguments, WakeLifecycleArguments,
        WakeLifecycleChange, WakeListArguments, WakeOperation, WakeOperationShowArguments,
        WakeSendArguments, WakeShowArguments, WakeToolRefusal, WakeWaitFirstFireArguments,
    },
};

use super::message_operations::MessageCallerAdmission;

struct WakeServices {
    admission: Arc<dyn MessageCallerAdmission>,
    port: Arc<dyn WakeCoordinationPort>,
    clock: Arc<dyn RuntimeClock>,
}

#[derive(Clone, Default)]
pub struct WakeOperations(Option<Arc<WakeServices>>);

impl WakeOperations {
    pub fn new(
        admission: Arc<dyn MessageCallerAdmission>,
        port: Arc<dyn WakeCoordinationPort>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self(Some(Arc::new(WakeServices {
            admission,
            port,
            clock,
        })))
    }

    fn services(&self) -> Result<&WakeServices, WakeToolRefusal> {
        self.0.as_deref().ok_or(WakeToolRefusal::NoCentralLink)
    }

    pub async fn admit_caller(
        &self,
        reported: Option<SessionId>,
    ) -> Result<AdmittedLocalSession, WakeToolRefusal> {
        let services = self.services()?;
        services.port.check_available()?;
        services
            .admission
            .admit(reported)
            .await
            .map_err(admission_refusal)
    }

    fn operation_id(&self, supplied: Option<&OperationId>) -> Result<OperationId, WakeToolRefusal> {
        if let Some(id) = supplied {
            return Ok(id.clone());
        }
        super::request_id_mint::mint_request_id(self.services()?.clock.as_ref())
            .and_then(|id| OperationId::try_from(id.as_str().to_owned()).ok())
            .ok_or(WakeToolRefusal::OperationIdUnavailable)
    }

    async fn run(
        &self,
        caller: &AdmittedLocalSession,
        operation: WakeOperation,
    ) -> Result<WakeAnswer, WakeToolRefusal> {
        self.services()?.port.run(caller, operation).await
    }

    pub async fn send(
        &self,
        caller: &AdmittedLocalSession,
        arguments: WakeSendArguments,
    ) -> Result<WakeAnswer, WakeToolRefusal> {
        let operation_id = self.operation_id(arguments.operation_id.as_ref())?;
        self.run(caller, arguments.into_operation(|| operation_id))
            .await
    }

    pub async fn list(
        &self,
        caller: &AdmittedLocalSession,
        arguments: WakeListArguments,
    ) -> Result<WakeAnswer, WakeToolRefusal> {
        self.run(caller, arguments.into_operation()).await
    }

    pub async fn show(
        &self,
        caller: &AdmittedLocalSession,
        arguments: WakeShowArguments,
    ) -> Result<WakeAnswer, WakeToolRefusal> {
        self.run(caller, arguments.into_operation()).await
    }

    pub async fn cancel(
        &self,
        caller: &AdmittedLocalSession,
        arguments: WakeLifecycleArguments,
    ) -> Result<WakeAnswer, WakeToolRefusal> {
        let operation_id = self.operation_id(arguments.operation_id.as_ref())?;
        self.run(
            caller,
            arguments.into_operation(WakeLifecycleChange::Cancel, || operation_id),
        )
        .await
    }

    pub async fn pause(
        &self,
        caller: &AdmittedLocalSession,
        arguments: WakeLifecycleArguments,
    ) -> Result<WakeAnswer, WakeToolRefusal> {
        let operation_id = self.operation_id(arguments.operation_id.as_ref())?;
        self.run(
            caller,
            arguments.into_operation(WakeLifecycleChange::Pause, || operation_id),
        )
        .await
    }

    pub async fn resume(
        &self,
        caller: &AdmittedLocalSession,
        arguments: WakeLifecycleArguments,
    ) -> Result<WakeAnswer, WakeToolRefusal> {
        let operation_id = self.operation_id(arguments.operation_id.as_ref())?;
        self.run(
            caller,
            arguments.into_operation(WakeLifecycleChange::Resume, || operation_id),
        )
        .await
    }

    pub async fn delivery_list(
        &self,
        caller: &AdmittedLocalSession,
        arguments: WakeDeliveryListArguments,
    ) -> Result<WakeAnswer, WakeToolRefusal> {
        self.run(caller, arguments.into_operation()).await
    }

    pub async fn delivery_show(
        &self,
        caller: &AdmittedLocalSession,
        arguments: WakeDeliveryShowArguments,
    ) -> Result<WakeAnswer, WakeToolRefusal> {
        self.run(caller, arguments.into_operation()).await
    }

    pub async fn delivery_reconcile(
        &self,
        caller: &AdmittedLocalSession,
        arguments: WakeDeliveryWriteArguments,
    ) -> Result<WakeAnswer, WakeToolRefusal> {
        let operation_id = self.operation_id(arguments.operation_id.as_ref())?;
        self.run(
            caller,
            arguments.into_operation(WakeDeliveryChange::Reconcile, || operation_id),
        )
        .await
    }

    pub async fn delivery_discard(
        &self,
        caller: &AdmittedLocalSession,
        arguments: WakeDeliveryWriteArguments,
    ) -> Result<WakeAnswer, WakeToolRefusal> {
        let operation_id = self.operation_id(arguments.operation_id.as_ref())?;
        self.run(
            caller,
            arguments.into_operation(WakeDeliveryChange::Discard, || operation_id),
        )
        .await
    }

    pub async fn retry_delivery(
        &self,
        caller: &AdmittedLocalSession,
        arguments: WakeDeliveryWriteArguments,
    ) -> Result<WakeAnswer, WakeToolRefusal> {
        let operation_id = self.operation_id(arguments.operation_id.as_ref())?;
        self.run(
            caller,
            arguments.into_operation(WakeDeliveryChange::RetryDelivery, || operation_id),
        )
        .await
    }

    pub async fn discard_delivery(
        &self,
        caller: &AdmittedLocalSession,
        arguments: WakeDeliveryWriteArguments,
    ) -> Result<WakeAnswer, WakeToolRefusal> {
        let operation_id = self.operation_id(arguments.operation_id.as_ref())?;
        self.run(
            caller,
            arguments.into_operation(WakeDeliveryChange::DiscardDelivery, || operation_id),
        )
        .await
    }

    pub async fn operation_show(
        &self,
        caller: &AdmittedLocalSession,
        arguments: WakeOperationShowArguments,
    ) -> Result<WakeAnswer, WakeToolRefusal> {
        self.run(caller, arguments.into_operation()).await
    }

    pub async fn wait_first_fire(
        &self,
        caller: &AdmittedLocalSession,
        arguments: WakeWaitFirstFireArguments,
    ) -> Result<FirstFireAnswer, WakeToolRefusal> {
        let wait_id = self.operation_id(None)?;
        self.services()?
            .port
            .wait_first_fire(caller, arguments.into_wait(|| wait_id))
            .await
    }
}

fn admission_refusal(refusal: MessageToolRefusal) -> WakeToolRefusal {
    match refusal {
        MessageToolRefusal::InvalidCaller => WakeToolRefusal::InvalidCaller,
        MessageToolRefusal::Caller(reason) => WakeToolRefusal::Caller(reason),
        MessageToolRefusal::Front(reason) => WakeToolRefusal::Front(reason),
        MessageToolRefusal::NoMessageLink => WakeToolRefusal::NoCentralLink,
        MessageToolRefusal::TransportUnavailable
        | MessageToolRefusal::InboxUnavailable
        | MessageToolRefusal::ReadAnswerLost => WakeToolRefusal::TransportUnavailable,
        MessageToolRefusal::InvalidAddress
        | MessageToolRefusal::RouterServiceIdAddress
        | MessageToolRefusal::InvalidBody
        | MessageToolRefusal::InvalidRequestId
        | MessageToolRefusal::InvalidArguments
        | MessageToolRefusal::InvalidInboxLimit => WakeToolRefusal::InvalidArguments,
        MessageToolRefusal::RequestIdUnavailable => WakeToolRefusal::OperationIdUnavailable,
        MessageToolRefusal::UnexpectedReply
        | MessageToolRefusal::Submission(_)
        | MessageToolRefusal::Recorded(_) => WakeToolRefusal::UnexpectedReply,
    }
}

#[cfg(test)]
#[path = "wake_operations_test.rs"]
mod tests;
