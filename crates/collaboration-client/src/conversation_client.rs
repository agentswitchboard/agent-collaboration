//! One conversation connection selected from the endpoint's advertised channel.
use crate::conversation_actor::{ConversationActor, codex_create_actors};
use crate::provider_conversations::{
    CompositeAnswer, LocalProviderOperations, ProviderConversations, composite_arguments,
    composite_call,
};
use crate::{
    AcpConversation, ClientError, CollaborationAccess, CollaborationClient,
    ConversationCreatePromptOutcome, PublicPromptContent,
};
use collaboration_protocol::ProviderIdentity;
use collaboration_protocol::{
    ChannelDescription, CodexGeneration, ConversationCreateOutcome, ConversationOperationFailure,
    ConversationOperationFailureKind, ConversationOperationFailureStage,
    ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, EndpointDescription, EndpointRef, NonEmptyText, OperationId,
    PositiveSeconds, ProviderOperationEffect, ProviderOperationStage, ProviderRequestedPolicy,
    ProviderRequestedSettings, ProviderWorkingDirectory, RouterAccess, SessionId, SessionRef,
    UuidIdentity,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, time::Duration};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationCreateInput {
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
        Self::create_and_prompt_with_transport(access, input, timeout, cancel, true).await
    }

    /// Keeps the CLI attached to its Codex prompt so Ctrl-C can report the known running target.
    /// Creation still uses the same authenticated collaboration API call.
    pub async fn create_then_prompt(
        access: &CollaborationAccess,
        input: ConversationCreatePromptInput,
        timeout: Duration,
        cancel: CancellationToken,
    ) -> Result<ConversationCreatePromptOutcome, ConversationClientError> {
        Self::create_and_prompt_with_transport(access, input, timeout, cancel, false).await
    }

    async fn create_and_prompt_with_transport(
        access: &CollaborationAccess,
        input: ConversationCreatePromptInput,
        timeout: Duration,
        cancel: CancellationToken,
        use_composite_codex_tool: bool,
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
        if use_composite_codex_tool
            && let Self::CodexAcp(codex) = &create_client
            && let Some(client) = codex.create_api()
        {
            validate_codex_create(&input.create)?;
            let arguments = composite_arguments(&input, timeout)?;
            return match composite_call(
                client,
                "conversation_create_and_prompt",
                arguments,
                timeout,
                Some((&cancel, &create_operation_id)),
            )
            .await?
            {
                CompositeAnswer::Settled(outcome) => Ok(outcome),
                CompositeAnswer::StillRunning => {
                    Ok(ConversationCreatePromptOutcome::CreatePending {
                        operation_id: create_operation_id,
                    })
                }
            };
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

    pub fn validate_create_input(
        input: &ConversationCreateInput,
        timeout: Duration,
    ) -> Result<(), ConversationClientError> {
        validate_create_shape(input, timeout)?;
        if actors_outside_service(input, &input.endpoint.service_id)? {
            return Err(ConversationClientError::InvalidInput(
                "creator and approver must belong to the selected service",
            ));
        }
        Ok(())
    }

    /// Validates a create for another Mac. The destination endpoint belongs to that Mac's
    /// Router, so its service ID is not this Mac's; the creator and approver sessions are
    /// sessions on this Mac and must belong to `local_service_id`.
    pub fn validate_remote_create_input(
        input: &ConversationCreateInput,
        local_service_id: &UuidIdentity,
        timeout: Duration,
    ) -> Result<(), ConversationClientError> {
        validate_create_shape(input, timeout)?;
        if actors_outside_service(input, local_service_id)? {
            return Err(ConversationClientError::InvalidInput(
                "for a create on another Mac, the creator and approver must be sessions on this Mac's Router",
            ));
        }
        Ok(())
    }

    /// Starts `input` on another enrolled Mac through Central. The creator is the calling
    /// session on this Mac, proven by the bearer token `access` presents; this Mac's Router
    /// asks Central to start the session on `target_machine_id`, using `input.endpoint`'s
    /// endpoint ID there.
    pub async fn create_on_machine(
        access: &CollaborationAccess,
        input: ConversationCreateInput,
        target_machine_id: &str,
        timeout: Duration,
    ) -> Result<ConversationCreateOutcome, ConversationClientError> {
        validate_create_shape(&input, timeout)?;
        if target_machine_id.is_empty() || target_machine_id.chars().any(char::is_whitespace) {
            return Err(ConversationClientError::InvalidInput(
                "target machine ID must be non-empty without whitespace",
            ));
        }
        let crate::collaboration_access::EndpointDirectoryReader::Api(client) =
            access.endpoint_directory("conversation-client").await?
        else {
            return Err(ConversationClientError::InvalidInput(
                "cross-Mac session creation goes through the Router's collaboration API",
            ));
        };
        Self::validate_remote_create_input(&input, &client.identity().service_id, timeout)?;
        let operation_id = input.operation_id.clone();
        let mut arguments = composite_arguments(&input, timeout)?;
        if let Some(fields) = arguments.as_object_mut() {
            fields.insert(
                "targetMachineId".to_owned(),
                serde_json::Value::from(target_machine_id),
            );
        }
        create_through_api(&client, arguments, timeout, operation_id).await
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

    pub async fn create(
        mut self,
        input: ConversationCreateInput,
        timeout: Duration,
    ) -> Result<ConversationCreateOutcome, ConversationClientError> {
        Self::validate_create_input(&input, timeout)?;
        let operation_id = input.operation_id.clone();
        match &mut self {
            Self::CodexAcp(codex) => {
                if codex.endpoint != input.endpoint {
                    return Err(ConversationClientError::InvalidInput(
                        "Codex ACP endpoint changed",
                    ));
                }
                let (created_by, approver) = validate_codex_create(&input)?;
                if let Some(client) = codex.create_api() {
                    let arguments = composite_arguments(&input, timeout)?;
                    return create_through_api(client, arguments, timeout, operation_id).await;
                }
                let request = crate::ConversationCreateRequest {
                    operation_id: operation_id.clone(),
                    endpoint: input.endpoint,
                    cwd: input.working_directory,
                    session: None,
                    fork: input.fork,
                    model: input.model,
                    effort: input.effort,
                    access: Some(match input.access {
                        RouterAccess::WriteRestricted => "write-restricted".to_owned(),
                        RouterAccess::WorkspaceWrite => "workspace-write".to_owned(),
                    }),
                    created_by: Some(created_by),
                    approver,
                    root_message_id: input.root_message_id,
                    mode: input.mode,
                };
                if let crate::collaboration_access::EndpointDirectoryReader::Local(router) =
                    &codex.directory
                    && String::from(request.endpoint.endpoint_id.clone()) == "codex-local"
                    && let Some(create) = router.create_codex_conversation(
                        request.clone(),
                        input.access,
                        codex.access.directory(),
                        timeout,
                    )
                {
                    return create.await;
                }
                let mut acp = codex.connect_acp().await?;
                let mut emit = |_event| Ok(());
                match tokio::time::timeout(
                    timeout,
                    acp.open_session_with_context(
                        &request,
                        &mut emit,
                        crate::acp_conversation::SetupUpdateDelivery::StreamToCaller,
                    ),
                )
                .await
                {
                    Ok(Ok(target)) => Ok(ConversationCreateOutcome::Created {
                        operation_id,
                        target,
                        effective_settings: acp.permission_mode.as_ref().map(
                            collaboration_protocol::CodexPermissionModeReport::effective_settings,
                        ),
                        permission_differences: acp.permission_differences.clone(),
                    }),
                    Ok(Err(error)) => Err(error.into()),
                    Err(_) => Ok(ConversationCreateOutcome::Pending { operation_id }),
                }
            }
            Self::ExternalProvider(provider) => {
                if provider.service_id() != input.endpoint.service_id {
                    return Err(ConversationClientError::InvalidInput(
                        "provider endpoint belongs to another service",
                    ));
                }
                let api_arguments = composite_arguments(&input, timeout)?;
                for (field, present) in [
                    ("fork", input.fork.is_some()),
                    ("rootMessageId", input.root_message_id.is_some()),
                ] {
                    if present {
                        return Err(unsupported(
                            &input.endpoint,
                            field,
                            &format!("omit {field} for this provider endpoint"),
                        ));
                    }
                }
                let working_directory = ProviderWorkingDirectory::try_from(
                    input
                        .working_directory
                        .to_str()
                        .ok_or(ConversationClientError::InvalidInput(
                            "working directory must be UTF-8",
                        ))?
                        .to_owned(),
                )
                .map_err(|_| ConversationClientError::InvalidInput("invalid working directory"))?;
                let work_roots = input
                    .work_roots
                    .iter()
                    .map(|root| {
                        root.to_str()
                            .map(str::to_owned)
                            .and_then(|root| ProviderWorkingDirectory::try_from(root).ok())
                            .ok_or(ConversationClientError::InvalidInput(
                                "a work root must be an absolute UTF-8 path",
                            ))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let request = collaboration_protocol::ConversationCreateRequest {
                    work_roots,
                    full_access_approval_id: input.full_access_approval_id,
                    operation_id: operation_id.clone(),
                    endpoint: input.endpoint,
                    generation: input.generation,
                    working_directory,
                    created_by: input.created_by.provider_identity()?,
                    approver: input
                        .approver
                        .as_ref()
                        .unwrap_or(&input.created_by)
                        .provider_identity()?,
                    requested_policy: ProviderRequestedPolicy {
                        access: input.access,
                    },
                    settings: if input.mode.is_some()
                        || input.model.is_some()
                        || input.effort.is_some()
                        || input.fast.is_some()
                    {
                        Some(ProviderRequestedSettings {
                            mode: input.mode,
                            model: input.model,
                            effort: input.effort,
                            fast: input.fast,
                        })
                    } else {
                        None
                    },

                    target_machine_id: None,
                };
                let wait_seconds = u32::try_from(timeout.as_secs())
                    .ok()
                    .and_then(|seconds| PositiveSeconds::try_from(seconds).ok())
                    .ok_or(ConversationClientError::InvalidInput(
                        "create timeout must be whole seconds within the supported range",
                    ))?;
                let router = match provider {
                    ProviderConversations::Api(client) => {
                        return create_through_api(client, api_arguments, timeout, operation_id)
                            .await;
                    }
                    ProviderConversations::Local(router) => router,
                };
                let operations = LocalProviderOperations(router.as_ref());
                let submitted = tokio::time::timeout(timeout, async {
                    operations.create_provider_conversation(request).await?;
                    let settled = operations
                        .wait_for_provider_conversation_operation(
                            ConversationOperationWaitRequest {
                                operation_id: operation_id.clone(),
                                timeout_seconds: wait_seconds,
                            },
                        )
                        .await?;
                    match settled.output {
                        ConversationOperationWaitOutput::Available {
                            settlement:
                                ConversationOperationSettlement::Created {
                                    target,
                                    effective_settings,
                                },
                        } => {
                            return Ok(ConversationCreateOutcome::Created {
                                operation_id: operation_id.clone(),
                                target,
                                effective_settings: Some(effective_settings),
                                permission_differences: Vec::new(),
                            });
                        }
                        ConversationOperationWaitOutput::Available {
                            settlement:
                                ConversationOperationSettlement::CreatedWithoutSettings {
                                    target,
                                    applied,
                                    failed,
                                    not_applied,
                                },
                        } => {
                            return Ok(ConversationCreateOutcome::CreatedWithoutSettings {
                                operation_id: operation_id.clone(),
                                target,
                                applied,
                                failed,
                                not_applied,
                            });
                        }
                        _ => {}
                    }
                    if settled.operation.stage == ProviderOperationStage::Terminal {
                        let effect = settled.operation.effect;
                        let kind = if effect == ProviderOperationEffect::Unknown {
                            ConversationOperationFailureKind::OutcomeUnknown
                        } else {
                            ConversationOperationFailureKind::ProviderRejected
                        };
                        let message = NonEmptyText::try_from(
                            "conversation create ended without a target; inspect the operation ID"
                                .to_owned(),
                        )
                        .map_err(|_| {
                            ConversationClientError::InvalidInput("invalid create failure message")
                        })?;
                        return Err(ConversationClientError::OperationFailure(Box::new(
                            ConversationOperationFailure {
                                kind,
                                stage: ConversationOperationFailureStage::Settlement,
                                effect,
                                message,
                                operation_id: Some(operation_id.clone()),
                                invalid_setting: None,
                                provider_code: None,
                                target: None,
                                endpoint: None,
                                availability: None,
                                permission_denial: None,
                            },
                        )));
                    }
                    Ok::<_, ConversationClientError>(ConversationCreateOutcome::Pending {
                        operation_id: operation_id.clone(),
                    })
                })
                .await;
                match submitted {
                    Ok(Ok(outcome)) => Ok(outcome),
                    Ok(Err(ConversationClientError::Client(ClientError::Timeout))) | Err(_) => {
                        Ok(ConversationCreateOutcome::Pending { operation_id })
                    }
                    Ok(Err(error)) => Err(error),
                }
            }
        }
    }
}

fn validate_codex_create(
    input: &ConversationCreateInput,
) -> Result<(SessionRef, Option<SessionRef>), ConversationClientError> {
    let actors = codex_create_actors(input)?;
    codex_mode_accepted(&input.endpoint, input.mode.as_deref())?;
    codex_fast_accepted(input.fast.as_deref())?;
    for (field, fix, present) in [
        (
            "generation",
            "omit the generation guard for this Codex ACP create",
            input.generation.is_some(),
        ),
        (
            "workRoots",
            "omit work roots for a Codex create",
            !input.work_roots.is_empty(),
        ),
        (
            "fullAccessApprovalId",
            "omit the full-access approval for a Codex create",
            input.full_access_approval_id.is_some(),
        ),
    ] {
        if present {
            return Err(unsupported(&input.endpoint, field, fix));
        }
    }
    Ok(actors)
}

/// Creates a provider conversation with one composite call to the collaboration API.
async fn create_through_api(
    client: &CollaborationClient,
    arguments: serde_json::Value,
    timeout: Duration,
    operation_id: OperationId,
) -> Result<ConversationCreateOutcome, ConversationClientError> {
    match composite_call(client, "conversation_create", arguments, timeout, None).await? {
        CompositeAnswer::Settled(outcome) => Ok(outcome),
        CompositeAnswer::StillRunning => Ok(ConversationCreateOutcome::Pending { operation_id }),
    }
}

/// Codex's auto is its workspace-write sandbox with the Router as reviewer, so
/// `auto` is the one mode name a Codex create accepts (R5).
fn codex_mode_accepted(
    endpoint: &EndpointRef,
    mode: Option<&str>,
) -> Result<(), ConversationClientError> {
    match mode {
        None | Some("auto") => Ok(()),
        Some(_) => Err(unsupported(
            endpoint,
            "mode",
            "use mode auto or omit mode for this Codex ACP create",
        )),
    }
}

/// Fast is an agent's own option; Codex has none, so any fast choice is
/// refused before anything starts (D1 R10).
fn codex_fast_accepted(fast: Option<&str>) -> Result<(), ConversationClientError> {
    match fast {
        None => Ok(()),
        Some(_) => Err(ConversationClientError::InvalidInput(
            "fast is a provider setting; Codex has none",
        )),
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

fn validate_create_shape(
    input: &ConversationCreateInput,
    timeout: Duration,
) -> Result<(), ConversationClientError> {
    if timeout.is_zero() || !input.working_directory.is_absolute() {
        return Err(ConversationClientError::InvalidInput(
            "create requires a positive timeout and absolute working directory",
        ));
    }
    Ok(())
}

/// Whether the creator or approver is a session outside `service_id`.
fn actors_outside_service(
    input: &ConversationCreateInput,
    service_id: &UuidIdentity,
) -> Result<bool, ConversationClientError> {
    let creator_outside = input
        .created_by
        .session()?
        .is_some_and(|creator| creator.endpoint.service_id != *service_id);
    let approver_outside = input
        .approver
        .as_ref()
        .map(ConversationActor::session)
        .transpose()?
        .flatten()
        .is_some_and(|approver| approver.endpoint.service_id != *service_id);
    Ok(creator_outside || approver_outside)
}

#[cfg(test)]
#[path = "conversation_client_test.rs"]
mod tests;
