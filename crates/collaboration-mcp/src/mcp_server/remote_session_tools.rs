//! Cross-Mac tools always authenticate the calling session before using its Central proof.
use super::{
    CallToolResult, CollaborationMcpServer, ConversationCreateOutcome,
    ConversationCreatePromptOutcome, ConversationPromptToolRequest, caller_auth,
    structured_tool_error, success_result, validation_failure,
};
use collaboration_client::PublicPromptContent;
use collaboration_contracts::{AuthenticatedSessionCreator, McpAuthenticatedCaller};
use collaboration_protocol::{
    MessageDelivery, OperationId,
    remote_sessions::{
        MachineId, PromptRemoteSessionRefusal as Refusal, RemotePromptInput,
        RemoteSessionError as Error, SessionAccessRefusal, SessionRef,
    },
};
use serde::Serialize;
use serde_json::json;
use std::time::Duration;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub(super) enum RemoteOrLocal<L, R> {
    Local(L),
    Remote(R),
}

pub(super) struct FollowUp {
    pub machine: MachineId,
    pub prompt_id: OperationId,
    pub message: PublicPromptContent,
    pub effort: Option<String>,
}

pub(super) fn session_caller(
    caller: &McpAuthenticatedCaller,
) -> Result<AuthenticatedSessionCreator, Box<CallToolResult>> {
    AuthenticatedSessionCreator::from_authenticated_caller(caller)
        .ok_or_else(|| Box::new(remote_error(Error::AuthenticationRequired, None)))
}

pub(super) fn remote_result<T: Serialize>(
    result: Result<T, Error>,
    after: Option<(OperationId, SessionRef)>,
) -> CallToolResult {
    match result {
        Ok(value) => success_result(&RemoteOrLocal::<(), _>::Remote(value)),
        Err(error) => remote_error(error, after),
    }
}

fn remote_error(error: Error, after: Option<(OperationId, SessionRef)>) -> CallToolResult {
    let message = match &error {
        Error::AuthenticationRequired => "An authenticated local session is required.".to_owned(),
        Error::Unavailable => "The enrolled Router link is unavailable.".into(),
        Error::OutcomeUnknown => "Outcome unknown. Retry with the same operation ID.".into(),
        Error::InvalidReply => "The remote reply was incomplete or inconsistent.".into(),
        Error::Failed { message } => message.clone(),
        Error::OutputLimitExceeded => "The answer exceeds the harness output limit.".into(),
        Error::OutputUnavailable { reason } => format!("The answer is unavailable ({reason})."),
        Error::Refused {
            reason: SessionAccessRefusal::CrossWorkspaceDenied {},
        }
        | Error::PromptRefused {
            reason: Refusal::CrossWorkspaceDenied {},
        } => "Between workspaces you can send messages, not control sessions.".into(),
        Error::PromptRefused {
            reason: Refusal::MachineRequiresUpdate { machine_label },
        } => format!("Update the Router on {machine_label}."),
        Error::PromptRefused {
            reason: Refusal::NotManagedSession {},
        } => "Interactive sessions take messages through message_send.".into(),
        Error::PromptRefused { reason } => format!("Remote prompt refused ({reason:?})."),
        Error::Refused { reason } => format!("Remote session request refused ({reason:?})."),
    };
    let mut data = json!(error);
    if let Some(fields) = data.as_object_mut() {
        fields.insert("message".into(), json!(message));
    }
    if let Some((create_operation_id, target)) = after {
        data = json!({"kind":"afterCreate","createOperationId":create_operation_id,"target":target,"message":message,"source":data});
    }
    structured_tool_error(data)
}

fn remote_text(
    message: PublicPromptContent,
    creator: &AuthenticatedSessionCreator,
) -> Result<collaboration_protocol::MessageText, Error> {
    match message {
        PublicPromptContent::HumanUser { text } => Ok(text),
        PublicPromptContent::Agent { sender, text } if &sender == creator.session() => Ok(text),
        PublicPromptContent::Agent { .. } => Err(Error::AuthenticationRequired),
    }
}

impl CollaborationMcpServer {
    pub(super) async fn prompt_on_machine(
        &self,
        request: ConversationPromptToolRequest,
        target: SessionRef,
        timeout: Duration,
        context: &rmcp::service::RequestContext<rmcp::service::RoleServer>,
    ) -> CallToolResult {
        let caller = caller_auth::authenticated_caller(context);
        let verified = match session_caller(&caller) {
            Ok(caller) => caller,
            Err(error) => return *error,
        };
        if caller_auth::conversation_actor_session(&request.requested_by).as_ref()
            != Some(verified.session())
        {
            return remote_error(Error::AuthenticationRequired, None);
        }
        let Some(operation_id) = request.operation_id else {
            return validation_failure("a remote prompt requires operationId");
        };
        let text = match remote_text(request.message, &verified) {
            Ok(text) => text,
            Err(error) => return remote_error(error, None),
        };
        let input = RemotePromptInput {
            target,
            operation_id,
            text,
            effort: request.effort,
            delivery: request.delivery,
        };
        remote_result(
            self.application
                .conversations()
                .prompt_remote_session(verified, input, timeout)
                .await,
            None,
        )
    }

    pub(super) async fn prompt_after_remote_create(
        &self,
        creator: AuthenticatedSessionCreator,
        outcome: ConversationCreateOutcome,
        follow: FollowUp,
        timeout: Duration,
    ) -> CallToolResult {
        let (create_id, target) = match outcome {
            ConversationCreateOutcome::Created {
                target,
                operation_id,
                ..
            } => (operation_id, target),
            ConversationCreateOutcome::Pending { operation_id } => {
                return success_result(&ConversationCreatePromptOutcome::CreatePending {
                    operation_id,
                });
            }
            ConversationCreateOutcome::CreatedWithoutSettings {
                operation_id,
                target,
                applied,
                failed,
                not_applied,
            } => {
                return success_result(&ConversationCreatePromptOutcome::CreatedWithoutSettings {
                    operation_id,
                    target,
                    applied,
                    failed,
                    not_applied,
                });
            }
        };
        let Ok(session_id) = String::from(target.session_id).parse() else {
            return validation_failure("created session has an invalid ID");
        };
        let target = SessionRef {
            machine_id: follow.machine,
            session_id,
        };
        let after = Some((create_id, target.clone()));
        let text = match remote_text(follow.message, &creator) {
            Ok(text) => text,
            Err(error) => return remote_error(error, after),
        };
        let input = RemotePromptInput {
            target,
            operation_id: follow.prompt_id,
            text,
            delivery: MessageDelivery::Auto,
            effort: follow.effort,
        };
        remote_result(
            self.application
                .conversations()
                .prompt_remote_session(creator, input, timeout)
                .await,
            after,
        )
    }
}
