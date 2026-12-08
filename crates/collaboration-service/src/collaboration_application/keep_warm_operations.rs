#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Caller admission and dispatch for prompt-cache keep-warm coordination.
use std::sync::Arc;

use switchboard_coordination_ports::{
    keep_warm_tools::{
        AdmittedLocalSession, KeepWarmAnswer, KeepWarmClearArguments, KeepWarmClearOutput,
        KeepWarmCoordinationPort, KeepWarmEffectiveArguments, KeepWarmEffectiveOutput,
        KeepWarmListArguments, KeepWarmListOutput, KeepWarmRequest, KeepWarmSetArguments,
        KeepWarmSetOutput, KeepWarmToggleArguments, KeepWarmToggleOutput, KeepWarmToolRefusal,
        SessionId,
    },
    message_tools::MessageToolRefusal,
};

use super::message_operations::MessageCallerAdmission;

struct KeepWarmServices {
    admission: Arc<dyn MessageCallerAdmission>,
    port: Arc<dyn KeepWarmCoordinationPort>,
}

/// Prompt-cache keep-warm operations exposed by `CollaborationApplication`.
#[derive(Clone, Default)]
pub struct KeepWarmOperations(Option<Arc<KeepWarmServices>>);

impl KeepWarmOperations {
    #[must_use]
    pub fn new(
        admission: Arc<dyn MessageCallerAdmission>,
        port: Arc<dyn KeepWarmCoordinationPort>,
    ) -> Self {
        Self(Some(Arc::new(KeepWarmServices { admission, port })))
    }

    fn services(&self) -> Result<&KeepWarmServices, KeepWarmToolRefusal> {
        self.0
            .as_deref()
            .ok_or(KeepWarmToolRefusal::NoCentralLink {})
    }

    pub async fn admit_caller(
        &self,
        reported: Option<SessionId>,
    ) -> Result<AdmittedLocalSession, KeepWarmToolRefusal> {
        let services = self.services()?;
        services.port.check_available()?;
        services
            .admission
            .admit(reported)
            .await
            .map_err(admission_refusal)
    }

    pub async fn set(
        &self,
        caller: &AdmittedLocalSession,
        arguments: KeepWarmSetArguments,
    ) -> Result<KeepWarmSetOutput, KeepWarmToolRefusal> {
        let request = arguments.into_request()?;
        match self.run(caller, request).await? {
            KeepWarmAnswer::Set { override_row } => Ok(KeepWarmSetOutput { override_row }),
            KeepWarmAnswer::Cleared { .. }
            | KeepWarmAnswer::Listed { .. }
            | KeepWarmAnswer::Effective { .. }
            | KeepWarmAnswer::SessionToggle { .. } => Err(KeepWarmToolRefusal::UnexpectedReply {}),
        }
    }

    pub async fn clear(
        &self,
        caller: &AdmittedLocalSession,
        arguments: KeepWarmClearArguments,
    ) -> Result<KeepWarmClearOutput, KeepWarmToolRefusal> {
        let request = arguments.into_request()?;
        match self.run(caller, request).await? {
            KeepWarmAnswer::Cleared { cleared } => Ok(KeepWarmClearOutput { cleared }),
            KeepWarmAnswer::Set { .. }
            | KeepWarmAnswer::Listed { .. }
            | KeepWarmAnswer::Effective { .. }
            | KeepWarmAnswer::SessionToggle { .. } => Err(KeepWarmToolRefusal::UnexpectedReply {}),
        }
    }

    /// Turns the calling session's own keep-warm on or off.
    pub async fn toggle(
        &self,
        caller: &AdmittedLocalSession,
        arguments: KeepWarmToggleArguments,
    ) -> Result<KeepWarmToggleOutput, KeepWarmToolRefusal> {
        match self.run(caller, arguments.into_request()?).await? {
            KeepWarmAnswer::SessionToggle {
                session_id,
                enabled,
                effective,
            } => Ok(KeepWarmToggleOutput {
                session_id,
                enabled,
                effective,
            }),
            KeepWarmAnswer::Set { .. }
            | KeepWarmAnswer::Cleared { .. }
            | KeepWarmAnswer::Listed { .. }
            | KeepWarmAnswer::Effective { .. } => Err(KeepWarmToolRefusal::UnexpectedReply {}),
        }
    }

    pub async fn list(
        &self,
        caller: &AdmittedLocalSession,
        arguments: KeepWarmListArguments,
    ) -> Result<KeepWarmListOutput, KeepWarmToolRefusal> {
        let request = arguments.into_request()?;
        match self.run(caller, request).await? {
            KeepWarmAnswer::Listed { overrides, next } => {
                Ok(KeepWarmListOutput { overrides, next })
            }
            KeepWarmAnswer::Set { .. }
            | KeepWarmAnswer::Cleared { .. }
            | KeepWarmAnswer::Effective { .. }
            | KeepWarmAnswer::SessionToggle { .. } => Err(KeepWarmToolRefusal::UnexpectedReply {}),
        }
    }

    pub async fn effective(
        &self,
        caller: &AdmittedLocalSession,
        arguments: KeepWarmEffectiveArguments,
    ) -> Result<KeepWarmEffectiveOutput, KeepWarmToolRefusal> {
        match self.run(caller, arguments.into_request()?).await? {
            KeepWarmAnswer::Effective { effective } => Ok(KeepWarmEffectiveOutput { effective }),
            KeepWarmAnswer::Set { .. }
            | KeepWarmAnswer::Cleared { .. }
            | KeepWarmAnswer::Listed { .. }
            | KeepWarmAnswer::SessionToggle { .. } => Err(KeepWarmToolRefusal::UnexpectedReply {}),
        }
    }

    async fn run(
        &self,
        caller: &AdmittedLocalSession,
        request: KeepWarmRequest,
    ) -> Result<KeepWarmAnswer, KeepWarmToolRefusal> {
        self.services()?.port.run(caller, request).await
    }
}

fn admission_refusal(refusal: MessageToolRefusal) -> KeepWarmToolRefusal {
    match refusal {
        MessageToolRefusal::Caller(reason) => KeepWarmToolRefusal::Caller { reason },
        MessageToolRefusal::InvalidCaller => KeepWarmToolRefusal::InvalidArguments {
            detail: "callerSessionId is invalid".to_owned(),
        },
        MessageToolRefusal::NoMessageLink | MessageToolRefusal::Front(_) => {
            KeepWarmToolRefusal::NoCentralLink {}
        }
        MessageToolRefusal::InvalidAddress
        | MessageToolRefusal::RouterServiceIdAddress
        | MessageToolRefusal::InvalidBody
        | MessageToolRefusal::InvalidRequestId
        | MessageToolRefusal::InvalidArguments
        | MessageToolRefusal::InvalidInboxLimit => KeepWarmToolRefusal::InvalidArguments {
            detail: "caller admission arguments were rejected".to_owned(),
        },
        MessageToolRefusal::TransportUnavailable
        | MessageToolRefusal::InboxUnavailable
        | MessageToolRefusal::ReadAnswerLost
        | MessageToolRefusal::RequestIdUnavailable => KeepWarmToolRefusal::TransportUnavailable {},
        MessageToolRefusal::UnexpectedReply
        | MessageToolRefusal::Submission(_)
        | MessageToolRefusal::Recorded(_) => KeepWarmToolRefusal::UnexpectedReply {},
    }
}
