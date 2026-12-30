#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Caller admission and dispatch for schedule coordination.

use router_clock::RuntimeClock;
use std::sync::Arc;
use switchboard_coordination_ports::{
    message_tools::MessageToolRefusal,
    schedule_tools::{
        AdmittedLocalSession, OperationId, ScheduleAnswer, ScheduleChange, ScheduleChangeArguments,
        ScheduleCoordinationPort, ScheduleCreateArguments, ScheduleCreateInstructionArguments,
        ScheduleExportArguments, ScheduleImportArguments, ScheduleListArguments,
        ScheduleListInstructionRevisionsArguments, ScheduleListInstructionsArguments,
        ScheduleOperation, ScheduleRunShowArguments, ScheduleRunsListArguments,
        ScheduleShowArguments, ScheduleShowInstructionArguments, ScheduleToolRefusal,
        ScheduleUpdateInstructionArguments, ScheduleUpdateInstructionTemplateArguments,
        ScheduleUpdateTimeoutArguments, ScheduleUpdateTimingArguments, SessionId,
    },
};

use super::message_operations::MessageCallerAdmission;

struct ScheduleServices {
    admission: Arc<dyn MessageCallerAdmission>,
    port: Arc<dyn ScheduleCoordinationPort>,
    clock: Arc<dyn RuntimeClock>,
}

#[derive(Clone, Default)]
pub struct ScheduleOperations(Option<Arc<ScheduleServices>>);

impl ScheduleOperations {
    pub fn new(
        admission: Arc<dyn MessageCallerAdmission>,
        port: Arc<dyn ScheduleCoordinationPort>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self(Some(Arc::new(ScheduleServices {
            admission,
            port,
            clock,
        })))
    }

    fn services(&self) -> Result<&ScheduleServices, ScheduleToolRefusal> {
        self.0.as_deref().ok_or(ScheduleToolRefusal::NoCentralLink)
    }

    pub async fn admit_caller(
        &self,
        reported: Option<SessionId>,
    ) -> Result<AdmittedLocalSession, ScheduleToolRefusal> {
        let services = self.services()?;
        services.port.check_available()?;
        services
            .admission
            .admit(reported)
            .await
            .map_err(admission_refusal)
    }

    fn operation_id(
        &self,
        supplied: Option<&OperationId>,
    ) -> Result<OperationId, ScheduleToolRefusal> {
        if let Some(id) = supplied {
            return Ok(id.clone());
        }
        super::request_id_mint::mint_request_id(self.services()?.clock.as_ref())
            .and_then(|id| OperationId::try_from(id.as_str().to_owned()).ok())
            .ok_or(ScheduleToolRefusal::OperationIdUnavailable)
    }

    async fn run(
        &self,
        caller: &AdmittedLocalSession,
        operation: ScheduleOperation,
    ) -> Result<ScheduleAnswer, ScheduleToolRefusal> {
        self.services()?.port.run(caller, operation).await
    }

    pub async fn create_instruction(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ScheduleCreateInstructionArguments,
    ) -> Result<ScheduleAnswer, ScheduleToolRefusal> {
        let id = self.operation_id(arguments.operation_id.as_ref())?;
        self.run(caller, arguments.into_operation(id)).await
    }
    pub async fn update_instruction_template(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ScheduleUpdateInstructionTemplateArguments,
    ) -> Result<ScheduleAnswer, ScheduleToolRefusal> {
        let id = self.operation_id(arguments.operation_id.as_ref())?;
        self.run(caller, arguments.into_operation(id)).await
    }
    pub async fn show_instruction(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ScheduleShowInstructionArguments,
    ) -> Result<ScheduleAnswer, ScheduleToolRefusal> {
        self.run(caller, arguments.into_operation()).await
    }
    pub async fn list_instructions(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ScheduleListInstructionsArguments,
    ) -> Result<ScheduleAnswer, ScheduleToolRefusal> {
        self.run(caller, arguments.into_operation()).await
    }
    pub async fn list_instruction_revisions(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ScheduleListInstructionRevisionsArguments,
    ) -> Result<ScheduleAnswer, ScheduleToolRefusal> {
        self.run(caller, arguments.into_operation()).await
    }
    pub async fn export(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ScheduleExportArguments,
    ) -> Result<ScheduleAnswer, ScheduleToolRefusal> {
        self.run(caller, arguments.into_operation()).await
    }
    pub async fn import(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ScheduleImportArguments,
    ) -> Result<ScheduleAnswer, ScheduleToolRefusal> {
        let id = self.operation_id(arguments.operation_id.as_ref())?;
        self.run(caller, arguments.into_operation(id)).await
    }
    pub async fn create(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ScheduleCreateArguments,
    ) -> Result<ScheduleAnswer, ScheduleToolRefusal> {
        let operation_id = self.operation_id(arguments.operation_id.as_ref())?;
        self.run(caller, arguments.into_operation(|| operation_id))
            .await
    }

    pub async fn list(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ScheduleListArguments,
    ) -> Result<ScheduleAnswer, ScheduleToolRefusal> {
        self.run(caller, arguments.into_operation()).await
    }

    pub async fn show(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ScheduleShowArguments,
    ) -> Result<ScheduleAnswer, ScheduleToolRefusal> {
        self.run(caller, arguments.into_operation()).await
    }

    pub async fn update_instruction(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ScheduleUpdateInstructionArguments,
    ) -> Result<ScheduleAnswer, ScheduleToolRefusal> {
        let operation_id = self.operation_id(arguments.operation_id.as_ref())?;
        self.run(caller, arguments.into_operation(|| operation_id))
            .await
    }

    pub async fn update_timing(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ScheduleUpdateTimingArguments,
    ) -> Result<ScheduleAnswer, ScheduleToolRefusal> {
        let operation_id = self.operation_id(arguments.operation_id.as_ref())?;
        self.run(caller, arguments.into_operation(|| operation_id))
            .await
    }
    pub async fn update_timeout(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ScheduleUpdateTimeoutArguments,
    ) -> Result<ScheduleAnswer, ScheduleToolRefusal> {
        let operation_id = self.operation_id(arguments.operation_id.as_ref())?;
        self.run(caller, arguments.into_operation(|| operation_id))
            .await
    }

    pub async fn disable(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ScheduleChangeArguments,
    ) -> Result<ScheduleAnswer, ScheduleToolRefusal> {
        let operation_id = self.operation_id(arguments.operation_id.as_ref())?;
        self.run(
            caller,
            arguments.into_operation(ScheduleChange::Disable, || operation_id),
        )
        .await
    }

    pub async fn enable(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ScheduleChangeArguments,
    ) -> Result<ScheduleAnswer, ScheduleToolRefusal> {
        let operation_id = self.operation_id(arguments.operation_id.as_ref())?;
        self.run(
            caller,
            arguments.into_operation(ScheduleChange::Enable, || operation_id),
        )
        .await
    }

    pub async fn runs_list(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ScheduleRunsListArguments,
    ) -> Result<ScheduleAnswer, ScheduleToolRefusal> {
        self.run(caller, arguments.into_operation()).await
    }

    pub async fn run_show(
        &self,
        caller: &AdmittedLocalSession,
        arguments: ScheduleRunShowArguments,
    ) -> Result<ScheduleAnswer, ScheduleToolRefusal> {
        self.run(caller, arguments.into_operation()).await
    }
}

fn admission_refusal(refusal: MessageToolRefusal) -> ScheduleToolRefusal {
    match refusal {
        MessageToolRefusal::InvalidCaller => ScheduleToolRefusal::InvalidCaller,
        MessageToolRefusal::Caller(reason) => ScheduleToolRefusal::Caller(reason),
        MessageToolRefusal::Front(reason) => ScheduleToolRefusal::Front(reason),
        MessageToolRefusal::NoMessageLink => ScheduleToolRefusal::NoCentralLink,
        MessageToolRefusal::TransportUnavailable
        | MessageToolRefusal::InboxUnavailable
        | MessageToolRefusal::ReadAnswerLost => ScheduleToolRefusal::TransportUnavailable,
        MessageToolRefusal::InvalidAddress
        | MessageToolRefusal::RouterServiceIdAddress
        | MessageToolRefusal::InvalidBody
        | MessageToolRefusal::InvalidRequestId
        | MessageToolRefusal::InvalidArguments
        | MessageToolRefusal::InvalidInboxLimit => ScheduleToolRefusal::InvalidArguments,
        MessageToolRefusal::RequestIdUnavailable => ScheduleToolRefusal::OperationIdUnavailable,
        MessageToolRefusal::UnexpectedReply
        | MessageToolRefusal::Submission(_)
        | MessageToolRefusal::Recorded(_) => ScheduleToolRefusal::UnexpectedReply,
    }
}

#[cfg(test)]
#[path = "schedule_operations_test.rs"]
mod tests;
