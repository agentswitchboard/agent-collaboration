//! One conversation connection selected from the endpoint's advertised channel.
#[path = "conversation_creation.rs"]
mod creation;
use crate::conversation_actor::ConversationActor;
#[cfg(test)]
use crate::conversation_actor::codex_create_actors;
use crate::provider_conversations::ProviderConversations;
use crate::{
    AcpConversation, ClientError, CollaborationAccess, CollaborationClient,
    ConversationCreatePromptOutcome, PublicPromptContent,
};
use collaboration_protocol::ProviderIdentity;
use collaboration_protocol::{
    ChannelDescription, CodexGeneration, ConversationCreateOutcome, ConversationOperationFailure,
    EndpointDescription, EndpointRef, NonEmptyText, OperationId, RouterAccess, SessionId,
    SessionRef, UuidIdentity,
};
#[cfg(test)]
use creation::{codex_fast_accepted, codex_mode_accepted};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, time::Duration};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationCreateInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_kind: Option<collaboration_protocol::RequestedSessionKind>,
    pub operation_id: OperationId,
    pub endpoint: EndpointRef,
    pub working_directory: PathBuf,
    pub access: RouterAccess,
    pub created_by: ConversationActor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approver: Option<ConversationActor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<CodexGeneration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Harness-defined fast option text validated against what the harness advertises.
    /// Absent defaults to off/standard when the harness offers a fast option.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_message_id: Option<UuidIdentity>,
    /// Folders the creator names as work roots for a Claude or Cursor session
    /// started in auto, on top of the Router's list (D1 R18).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub work_roots: Vec<PathBuf>,
    /// The Mac owner's approved `session_full_access` (D119, P1) for a start
    /// in a full-access mode; the Host uses it once at Central before launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_access_approval_id: Option<workspace_ids::SessionApprovalId>,
}

impl ConversationCreateInput {
    /// Uses the caller as approval authority when the caller leaves it unspecified.
    pub fn default_approver(&mut self) {
        self.approver.get_or_insert_with(|| self.created_by.clone());
    }
}

#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationLoadInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<OperationId>,
    pub target: SessionRef,
    pub working_directory: PathBuf,
    pub requested_by: ProviderIdentity,
    #[serde(default)]
    pub approver: Option<ProviderIdentity>,
    pub access: RouterAccess,
    #[serde(default)]
    pub generation: Option<CodexGeneration>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationPromptInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<OperationId>,
    pub target: SessionRef,
    #[serde(default)]
    pub working_directory: Option<PathBuf>,
    pub requested_by: ConversationActor,
    #[serde(default)]
    pub approver: Option<ProviderIdentity>,
    pub message: PublicPromptContent,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub generation: Option<CodexGeneration>,
    /// What a busy provider session does with the prompt (D1 R12): auto
    /// steers if the agent can and otherwise says cannot steer; queue waits
    /// for the running turn to end; steer steers or is refused.
    #[serde(default)]
    pub delivery: collaboration_protocol::MessageDelivery,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationCancelInput {
    pub operation_id: OperationId,
    pub target_operation_id: OperationId,
    pub target: SessionRef,
    pub requested_by: ConversationActor,
    #[serde(default)]
    pub approver: Option<ProviderIdentity>,
    #[serde(default)]
    pub generation: Option<CodexGeneration>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationCreatePromptInput {
    pub create: ConversationCreateInput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_operation_id: Option<OperationId>,
    pub message: PublicPromptContent,
    #[serde(default)]
    pub prompt_effort: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConversationClientError {
    #[error(transparent)]
    Client(#[from] ClientError),
    #[error(transparent)]
    Codex(Box<crate::OperationError>),
    #[error("{}", failure.message)]
    AdapterFailure {
        failure: Box<collaboration_protocol::AdapterOperationFailure>,
        target: Option<Box<SessionRef>>,
        turn_id: Option<NonEmptyText>,
    },
    #[error("{field} is unsupported by {endpoint:?}; {fix}")]
    UnsupportedInput {
        endpoint: EndpointRef,
        field: &'static str,
        fix: String,
    },
    #[error("invalid conversation input: {0}")]
    InvalidInput(&'static str),
    #[error("conversation endpoint {endpoint:?} is unavailable: {reason}; {fix}")]
    UnavailableEndpoint {
        endpoint: EndpointRef,
        reason: String,
        fix: String,
    },
    #[error("{operation} on {endpoint:?} requires a caller UUIDv7 operation ID")]
    MissingOperationId {
        endpoint: EndpointRef,
        operation: &'static str,
    },
    #[error("conversation create operation failed: {0:?}")]
    OperationFailure(Box<ConversationOperationFailure>),
    #[error("caller detached from conversation operation {operation_id:?}")]
    CallerCancelled { operation_id: OperationId },
    #[error("conversation was created, but its prompt did not complete: {source}")]
    AfterCreate {
        create_operation_id: OperationId,
        target: SessionRef,
        #[source]
        source: Box<ConversationClientError>,
    },
}

impl From<crate::OperationError> for ConversationClientError {
    fn from(error: crate::OperationError) -> Self {
        Self::Codex(Box::new(error))
    }
}

pub enum ConversationClient {
    CodexAcp(Box<CodexConversationClient>),
    ExternalProvider(ProviderConversations),
}

pub struct CodexConversationClient {
    access: CollaborationAccess,
    endpoint: EndpointRef,
    directory: crate::collaboration_access::EndpointDirectoryReader,
}

impl CodexConversationClient {
    pub(crate) async fn connect_acp(&self) -> Result<AcpConversation, ConversationClientError> {
        let acp =
            AcpConversation::connect_with_context(&self.access, self.endpoint.endpoint_id.clone())
                .await?;
        if acp.endpoint() != &self.endpoint {
            return Err(
                ClientError::Protocol("conversation endpoint changed during connect").into(),
            );
        }
        Ok(acp)
    }

    fn create_api(&self) -> Option<&CollaborationClient> {
        if String::from(self.endpoint.endpoint_id.clone()) != "codex-local" {
            return None;
        }
        match &self.directory {
            crate::collaboration_access::EndpointDirectoryReader::Api(client) => Some(client),
            crate::collaboration_access::EndpointDirectoryReader::Local(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ConversationTransport {
    CodexAcp,
    ExternalProvider,
}

impl ConversationClient {
    pub fn validate_operation_id(
        &self,
        endpoint: &EndpointRef,
        operation_id: Option<&OperationId>,
        operation: &'static str,
    ) -> Result<(), ConversationClientError> {
        match self {
            Self::CodexAcp(_) if operation_id.is_some() => {
                Err(ConversationClientError::UnsupportedInput {
                    endpoint: endpoint.clone(),
                    field: "operationId",
                    fix: "omit the operation ID for Codex prompts; it is not inspectable"
                        .to_owned(),
                })
            }
            Self::ExternalProvider(_) if operation_id.is_none() => {
                Err(ConversationClientError::MissingOperationId {
                    endpoint: endpoint.clone(),
                    operation,
                })
            }
            _ => Ok(()),
        }
    }

    pub async fn create_and_prompt(
        access: &CollaborationAccess,
        input: ConversationCreatePromptInput,
        timeout: Duration,
        cancel: CancellationToken,
    ) -> Result<ConversationCreatePromptOutcome, ConversationClientError> {
        if input.create.fork.is_some() {
            return Err(ConversationClientError::InvalidInput(
                "create-and-prompt requires a fresh destination",
            ));
        }
        Self::validate_create_input(&input.create, timeout)?;
        let create_operation_id = input.create.operation_id.clone();
        let endpoint = input.create.endpoint.clone();
        let requested_by = input.create.created_by.clone();
        let approver = input
            .create
            .approver
            .as_ref()
            .map(ConversationActor::provider_identity)
            .transpose()?;
        let generation = input.create.generation.clone();
        let working_directory = input.create.working_directory.clone();
        let create_client = Self::connect(access, &endpoint).await?;
        create_client.validate_operation_id(
            &endpoint,
            input.prompt_operation_id.as_ref(),
            "prompt",
        )?;
        // The prompt would refuse it too, but only after the session exists.
        if matches!(create_client, Self::ExternalProvider(_)) && input.prompt_effort.is_some() {
            return Err(unsupported(
                &endpoint,
                "promptEffort",
                "omit promptEffort for this provider endpoint; create.effort sets the session's effort",
            ));
        }
        let created = tokio::select! {
            _ = cancel.cancelled() => return Err(ConversationClientError::CallerCancelled { operation_id: create_operation_id }),
            result = create_client.create(input.create, timeout) => result?,
        };
        let target = match created {
            ConversationCreateOutcome::Created { target, .. } => target,
            ConversationCreateOutcome::CreatedWithoutSettings {
                operation_id,
                target,
                applied,
                failed,
                not_applied,
            } => {
                return Ok(ConversationCreatePromptOutcome::CreatedWithoutSettings {
                    operation_id,
                    target,
                    applied,
                    failed,
                    not_applied,
                });
            }
            ConversationCreateOutcome::Pending { operation_id } => {
                return Ok(ConversationCreatePromptOutcome::CreatePending { operation_id });
            }
        };
        let client = Self::connect(access, &endpoint).await.map_err(|source| {
            ConversationClientError::AfterCreate {
                create_operation_id: create_operation_id.clone(),
                target: target.clone(),
                source: Box::new(source),
            }
        })?;
        let native = matches!(client, Self::CodexAcp(_));
        let prompt_input = ConversationPromptInput {
            operation_id: input.prompt_operation_id,
            target: target.clone(),
            working_directory: native.then_some(working_directory),
            requested_by,
            approver,
            message: input.message,
            effort: input.prompt_effort,
            generation,
            // A new session is idle, so its first prompt simply starts a turn.
            delivery: collaboration_protocol::MessageDelivery::Auto,
        };
        let prompt_operation_id = prompt_input.operation_id.clone();
        let prompt = if native {
            client.prompt(prompt_input, timeout, cancel).await
        } else {
            let detach = cancel.clone();
            tokio::select! {
                _ = detach.cancelled() => match prompt_operation_id {
                    Some(operation_id) => Err(ConversationClientError::CallerCancelled { operation_id }),
                    None => Err(ConversationClientError::MissingOperationId { endpoint: endpoint.clone(), operation: "prompt" }),
                },
                result = client.prompt(prompt_input, timeout, cancel) => result,
            }
        }.map_err(|source| ConversationClientError::AfterCreate {
            create_operation_id: create_operation_id.clone(),
            target: target.clone(),
            source: Box::new(source),
        })?;
        Ok(ConversationCreatePromptOutcome::Prompt {
            create_operation_id,
            prompt: Box::new(prompt),
        })
    }

    /// Keeps the CLI attached to its Codex prompt so Ctrl-C can report the known running target.
    /// Creation still uses the same authenticated collaboration API call.
    pub async fn create_then_prompt(
        access: &CollaborationAccess,
        input: ConversationCreatePromptInput,
        timeout: Duration,
        cancel: CancellationToken,
    ) -> Result<ConversationCreatePromptOutcome, ConversationClientError> {
        Self::create_and_prompt(access, input, timeout, cancel).await
    }

    pub async fn connect(
        access: &CollaborationAccess,
        target: &EndpointRef,
    ) -> Result<Self, ConversationClientError> {
        let endpoints = access.endpoint_directory("conversation-client").await?;
        if target.service_id != endpoints.service_id() {
            return Err(
                ClientError::Protocol("conversation endpoint belongs to another service").into(),
            );
        }
        let endpoint = endpoints
            .endpoints()
            .await?
            .endpoints
            .into_iter()
            .find(|endpoint| endpoint.endpoint == *target)
            .ok_or(ClientError::Protocol("conversation endpoint not found"))?;
        if let collaboration_protocol::EndpointAvailability::Unavailable { reason, fix, .. } =
            &endpoint.availability
        {
            return Err(ConversationClientError::UnavailableEndpoint {
                endpoint: target.clone(),
                reason: String::from(reason.clone()),
                fix: fix.as_ref().map_or_else(
                    || "no fix is published by the endpoint catalog".to_owned(),
                    |fix| String::from(fix.clone()),
                ),
            });
        }
        match advertised_conversation_transport(&endpoint)? {
            ConversationTransport::CodexAcp => {
                Ok(Self::CodexAcp(Box::new(CodexConversationClient {
                    access: access.clone(),
                    endpoint: target.clone(),
                    directory: endpoints,
                })))
            }
            ConversationTransport::ExternalProvider => Ok(Self::ExternalProvider(match access {
                CollaborationAccess::Local { router, .. } => {
                    ProviderConversations::Local(std::sync::Arc::clone(router))
                }
                CollaborationAccess::Api { .. } => match endpoints {
                    crate::collaboration_access::EndpointDirectoryReader::Api(client) => {
                        ProviderConversations::Api(Box::new(client))
                    }
                    crate::collaboration_access::EndpointDirectoryReader::Local(router) => {
                        ProviderConversations::Local(router)
                    }
                },
            })),
        }
    }

    #[must_use]
    pub fn transport(&self) -> &'static str {
        match self {
            Self::CodexAcp(_) => "codexAcp",
            Self::ExternalProvider(_) => "externalProvider",
        }
    }
}
pub(crate) fn unsupported(
    endpoint: &EndpointRef,
    field: &'static str,
    fix: &str,
) -> ConversationClientError {
    ConversationClientError::UnsupportedInput {
        endpoint: endpoint.clone(),
        field,
        fix: format!("{fix} ({})", String::from(endpoint.endpoint_id.clone())),
    }
}

fn advertised_conversation_transport(
    endpoint: &EndpointDescription,
) -> Result<ConversationTransport, ClientError> {
    let mut selected = None;
    for channel in &endpoint.channels {
        let candidate = match channel {
            ChannelDescription::Acp { .. } => Some(ConversationTransport::CodexAcp),
            ChannelDescription::ExternalProvider { .. } => {
                Some(ConversationTransport::ExternalProvider)
            }
            ChannelDescription::NativeCodex { .. } => None,
        };
        if let Some(candidate) = candidate
            && selected.replace(candidate).is_some()
        {
            return Err(ClientError::Protocol("ambiguous conversation transport"));
        }
    }
    selected.ok_or(ClientError::UnsupportedCapability("conversation transport"))
}

#[cfg(test)]
#[path = "conversation_client_test.rs"]
mod tests;
