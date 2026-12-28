//! Creation, validation and settlement over the selected transport.
use super::{ConversationClient, ConversationClientError, ConversationCreateInput, unsupported};
use crate::conversation_actor::{ConversationActor, codex_create_actors};
use crate::provider_conversations::{
    CompositeAnswer, LocalProviderOperations, ProviderConversations, composite_arguments,
    composite_call,
};
use crate::{
    ClientError, CollaborationAccess, CollaborationClient, ConversationCreatePromptInput,
    RemoteCreatePromptResult,
};
use collaboration_protocol::{
    ConversationCreateOutcome, ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, ConversationOperationSettlement,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest, EndpointRef, McpEndpoint,
    NonEmptyText, OperationId, PositiveSeconds, ProviderOperationEffect, ProviderOperationStage,
    ProviderRequestedPolicy, ProviderRequestedSettings, ProviderWorkingDirectory, RouterAccess,
    SessionRef, UuidIdentity, remote_sessions::MachineId,
};
use serde_json::json;
use std::time::Duration;

impl ConversationClient {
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

    pub async fn create_and_prompt_on_machine(
        client: &CollaborationClient,
        machine: &MachineId,
        input: &ConversationCreatePromptInput,
        timeout: Duration,
    ) -> Result<RemoteCreatePromptResult, ClientError> {
        let mut arguments = json!(input);
        let fields = arguments
            .as_object_mut()
            .ok_or(ClientError::InvalidRequest("invalid create arguments"))?;
        fields.insert("targetMachineId".into(), json!(machine));
        fields.insert("timeoutSeconds".into(), json!(timeout.as_secs()));
        let value = client
            .connection
            .call_with_timeout(
                McpEndpoint::Session,
                "conversation_create_and_prompt",
                arguments,
                timeout
                    .saturating_mul(2)
                    .saturating_add(Duration::from_secs(30)),
            )
            .await?;
        serde_json::from_value(value)
            .map_err(|_| ClientError::Protocol("invalid remote create and prompt result"))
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
                    session_kind: input.session_kind,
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
                    session_kind: input.session_kind,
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
pub(super) fn codex_mode_accepted(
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
pub(super) fn codex_fast_accepted(fast: Option<&str>) -> Result<(), ConversationClientError> {
    match fast {
        None => Ok(()),
        Some(_) => Err(ConversationClientError::InvalidInput(
            "fast is a provider setting; Codex has none",
        )),
    }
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
