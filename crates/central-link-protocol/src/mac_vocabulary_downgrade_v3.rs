//! A different creator or harness would authorize a different launch.
#![deny(clippy::wildcard_enum_match_arm)]

use crate::{
    CentralCallReply, DataFrame, MacCall, ProtocolError, TypedCallResult,
    session_create_rpc::{
        CreateRemoteSessionRefusal, CreateRemoteSessionReply, RemoteCreateCreator,
    },
};
use fleet_identity_protocol::HarnessKind;

impl MacCall {
    #[must_use]
    pub fn requires_v3(&self) -> bool {
        match self {
            Self::CreateSession(request) => {
                request.body.agent_program == HarnessKind::Codex
                    || matches!(
                        request.body.creator,
                        RemoteCreateCreator::OrdinarySessionCreator { .. }
                    )
            }
            Self::ControlSession(_)
            | Self::PromptSession(_)
            | Self::StagePromptPart(_)
            | Self::ReadPromptPart(_)
            | Self::DeliverRemotePromptOutcome(_) => true,
            Self::DeliverEnding(_)
            | Self::ApplyMachineProfilePolicy(_)
            | Self::BeginMachineOnboarding(_)
            | Self::CancelMachineOnboarding(_)
            | Self::SubmitMachineOnboardingEnvelope(_)
            | Self::SyncWorkspaceExtensions(_)
            | Self::ApprovalNotice(_)
            | Self::StartScheduleRun(_)
            | Self::SessionAdmissionApproved(_) => false,
            #[cfg(any(test, feature = "test-support"))]
            Self::MacProbe(_) => false,
        }
    }
}

pub(super) fn adapt_data_frame_below_3(
    frame: &DataFrame,
    reader: u16,
) -> Result<Option<DataFrame>, ProtocolError> {
    if let DataFrame::CallMac { request, .. } = frame
        && request.requires_v3()
    {
        return Err(ProtocolError::VocabularyTooOld {
            required: 3,
            reader,
        });
    }
    if let DataFrame::CentralCallReply {
        correlation_id,
        result,
    } = frame
        && let TypedCallResult::Answered {
            reply: CentralCallReply::CreateSession(envelope),
        } = result.as_ref()
        && let CreateRemoteSessionReply::Refused {
            reason: CreateRemoteSessionRefusal::MachineRequiresUpdate { machine_label },
        } = &envelope.body
    {
        let mut older = envelope.clone();
        older.body = CreateRemoteSessionReply::Refused {
            reason: CreateRemoteSessionRefusal::execution_failed(format!(
                "update the Router on {machine_label}"
            )),
        };
        return Ok(Some(DataFrame::CentralCallReply {
            correlation_id: correlation_id.clone(),
            result: Box::new(TypedCallResult::Answered {
                reply: CentralCallReply::CreateSession(older),
            }),
        }));
    }
    Ok(None)
}
