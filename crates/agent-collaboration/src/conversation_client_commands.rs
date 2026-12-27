//! Shared client routing for create, target prompt, load, and cancel CLI commands.
use super::create_input_validation::validate_create_endpoint_options;
use super::{
    CancelArguments, CancellationToken, ClientError, CloseArguments, CodexGeneration,
    CollaborationClient, ConversationAccess, ConversationActor, ConversationCancelInput,
    ConversationClient, ConversationClientError, ConversationCreateInput,
    ConversationCreateOutcome, ConversationCreatePromptInput, ConversationCreatePromptOutcome,
    ConversationLoadInput, ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationResult, ConversationPromptInput, ConversationRecord,
    ConversationStopReason, CreateArguments, Duration, EndpointRef, LoadArguments, OperationEffect,
    OperationFailure, OperationId, PromptArguments, PublicPromptContent, RouterAccess, SessionId,
    SessionRef, Write, conversation_target, current_session_ref, io, operation_failure_exit,
    operation_failure_from_client_error, parse_full_access_approval_id, prepare,
    validate_choice_value,
};

#[path = "conversation_fork_command.rs"]
mod fork_command;
#[path = "conversation_client_command_reporting.rs"]
mod reporting;
pub(super) use fork_command::run_fork_prompt;
use reporting::{
    emit_cancel_submission, emit_create_outcome, emit_create_start, emit_operation_outcome,
    emit_operation_start, endpoint_has_provider_channel, operation_result_exit,
    parse_cli_generation, parse_cli_operation_id, parse_optional_session_ref, parse_session_ref,
    report_conversation_failure, report_create_client_error,
    report_uninspectable_codex_operation_id, resolve_create_endpoint,
};

#[path = "conversation_client_lifecycle.rs"]
mod lifecycle;
pub(super) use lifecycle::{run_close, run_reopen, run_resume};

#[derive(Clone, Copy, clap::ValueEnum)]
pub(super) enum ConversationDelivery {
    Auto,
    Queue,
    Steer,
}

impl ConversationDelivery {
    const fn message_delivery(self) -> collaboration_client::protocol::MessageDelivery {
        use collaboration_client::protocol::MessageDelivery;
        match self {
            Self::Auto => MessageDelivery::Auto,
            Self::Queue => MessageDelivery::Queue,
            Self::Steer => MessageDelivery::Steer,
        }
    }
}

pub(super) fn run_create(args: CreateArguments) -> i32 {
    if let Err(failure) = validate_create_endpoint_options(&args) {
        return crate::endpoint_commands::report_failure(
            failure.kind,
            &failure.message,
            failure.exit_code,
            args.json,
        );
    }
    let directory = match crate::endpoint_commands::resolve_directory(args.service_directory) {
        Ok(value) => value,
        Err(error) => {
            return crate::endpoint_commands::report_failure("invalidField", &error, 2, args.json);
        }
    };
    if !args.cwd.is_absolute()
        || args
            .mode
            .as_deref()
            .is_some_and(|value| validate_choice_value(value, "--mode").is_err())
        || args
            .model
            .as_deref()
            .is_some_and(|value| validate_choice_value(value, "--model").is_err())
        || args
            .effort
            .as_deref()
            .is_some_and(|value| validate_choice_value(value, "--effort").is_err())
    {
        return crate::endpoint_commands::report_failure(
            "invalidField",
            "Create requires an absolute --cwd and non-empty supplied --mode/--model/--effort",
            2,
            args.json,
        );
    }
    let operation_id = match args.operation_id.as_deref() {
        Some(value) => match OperationId::try_from(value.to_owned()) {
            Ok(value) => value,
            Err(_) => {
                return crate::endpoint_commands::report_failure(
                    "invalidField",
                    "operation ID must be a canonical lowercase RFC UUIDv7",
                    2,
                    args.json,
                );
            }
        },
        None => OperationId::generate(),
    };
    let generation: Option<CodexGeneration> = match args
        .generation
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
    {
        Ok(value) => value,
        Err(_) => {
            return crate::endpoint_commands::report_failure(
                "invalidField",
                "invalid --generation JSON",
                2,
                args.json,
            );
        }
    };
    let full_access_approval_id =
        match parse_full_access_approval_id(args.full_access_approval_id.as_deref()) {
            Ok(value) => value,
            Err(message) => {
                return crate::endpoint_commands::report_failure(
                    "invalidField",
                    message,
                    2,
                    args.json,
                );
            }
        };
    let fork: Option<SessionId> = match args.fork.map(TryInto::try_into).transpose() {
        Ok(value) => value,
        Err(_) => {
            return crate::endpoint_commands::report_failure(
                "invalidField",
                "invalid --fork session ID",
                2,
                args.json,
            );
        }
    };
    let timeout = Duration::from_secs(args.timeout_seconds);
    if u32::try_from(args.timeout_seconds).is_err() {
        return crate::endpoint_commands::report_failure(
            "invalidField",
            "timeout seconds exceed the supported range",
            2,
            args.json,
        );
    }
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(value) => value,
        Err(_) => return 3,
    };
    runtime.block_on(async move {
        let endpoint = match resolve_create_endpoint(&directory, &args.endpoint).await {
            Ok(value) => value,
            Err(error) => return report_create_client_error(error, &operation_id, args.json),
        };
        // A create on another Mac names that Mac's endpoint, whose service ID may be the other
        // Router's; the creator is a session on this Mac, so it binds to this Router's service.
        let creator_service_id = if args.target_machine_id.is_some() {
            match crate::caller_token::connect_as_caller(&directory).await {
                Ok(client) => client.identity().service_id.clone(),
                Err(error) => {
                    return report_create_client_error(error.into(), &operation_id, args.json);
                }
            }
        } else {
            endpoint.service_id.clone()
        };
        let creator = match args.from.as_deref() {
            Some(value) => match serde_json::from_str::<ConversationActor>(value) {
                Ok(value) => value,
                Err(_) => {
                    return crate::endpoint_commands::report_failure(
                        "invalidField",
                        "--from must be a SessionRef or typed Identity JSON",
                        2,
                        args.json,
                    );
                }
            },
            None => match current_session_ref(&creator_service_id, None) {
                Ok(value) => value.into(),
                Err(message) => {
                    let protocol_message = if std::env::var_os("SWITCHBOARD_SESSION_ID").is_some()
                        && message.contains("SWITCHBOARD_SESSION_ID")
                    {
                        "SWITCHBOARD_SESSION_ID names the session, but no harness variable names its endpoint; pass --from with its SessionRef JSON"
                    } else {
                        "current session identity unavailable; run agent-collaboration whoami --json or pass --from SessionRef JSON"
                    };
                    return report_conversation_failure(
                        operation_failure_from_client_error(
                            ClientError::Protocol(protocol_message),
                            OperationEffect::None,
                        ),
                        None,
                        args.json,
                    );
                }
            },
        };
        let approver = if args.approver_owner {
            match collaboration_client::resolve_owner_human_id().await {
                Ok(human_id) => Some(ConversationActor::Typed(
                    message_board::Identity::Human { human_id },
                )),
                Err(_) => {
                    return crate::endpoint_commands::report_failure(
                        "unavailable",
                        "owner identity lookup failed; use explicit --approver Identity JSON or retry",
                        3,
                        args.json,
                    );
                }
            }
        } else {
            match args.approver.as_deref() {
                Some(value) => match serde_json::from_str::<ConversationActor>(value) {
                    Ok(value) => Some(value),
                    Err(_) => {
                        return crate::endpoint_commands::report_failure(
                            "invalidField",
                            "--approver must be a SessionRef or typed Identity JSON",
                            2,
                            args.json,
                        );
                    }
                },
                None => Some(creator.clone()),
            }
        };
        let root_message_id = match args.root_message_id.map(TryInto::try_into).transpose() {
            Ok(value) => value,
            Err(_) => {
                return crate::endpoint_commands::report_failure(
                    "invalidField",
                    "invalid root message ID",
                    2,
                    args.json,
                );
            }
        };
        let request = ConversationCreateInput {
            work_roots: args.work_roots,
            operation_id: operation_id.clone(),
            endpoint: endpoint.clone(),
            working_directory: args.cwd,
            fork,
            generation,
            model: args.model,
            mode: args.mode,
            effort: args.effort,
            fast: args.fast,
            access: match args.access {
                ConversationAccess::WriteRestricted => RouterAccess::WriteRestricted,
                ConversationAccess::WorkspaceWrite => RouterAccess::WorkspaceWrite,
            },
            created_by: creator,
            approver,
            root_message_id,
            full_access_approval_id,
        };
        let validated = if args.target_machine_id.is_some() {
            ConversationClient::validate_remote_create_input(&request, &creator_service_id, timeout)
        } else {
            ConversationClient::validate_create_input(&request, timeout)
        };
        if let Err(error) = validated {
            return report_create_client_error(error, &operation_id, args.json);
        }
        if emit_create_start(&operation_id, args.json).is_err() {
            return 3;
        }
        let created = match args.target_machine_id.as_deref() {
            Some(target_machine_id) => match crate::caller_token::caller_access(&directory) {
                Ok(access) => {
                    ConversationClient::create_on_machine(&access, request, target_machine_id, timeout)
                        .await
                }
                Err(error) => Err(error.into()),
            },
            None => match crate::caller_token::connect_conversation_as_caller(&directory, &endpoint).await {
                Ok(client) => client.create(request, timeout).await,
                Err(error) => Err(error),
            },
        };
        match created {
            Ok(outcome) => emit_create_outcome(&outcome, args.json).map_or(3, |()| {
                if matches!(outcome, ConversationCreateOutcome::CreatedWithoutSettings { .. }) {
                    4
                } else {
                    0
                }
            }),
            Err(error) => report_create_client_error(error, &operation_id, args.json),
        }
    })
}

pub(super) fn run_new_prompt(args: PromptArguments) -> i32 {
    let (directory, text) = match prepare(&args) {
        Ok(value) => value,
        Err(message) => {
            return crate::endpoint_commands::report_failure(
                "invalidField",
                &message,
                2,
                args.json,
            );
        }
    };
    let create_operation_id = match parse_cli_operation_id(args.operation_id.as_deref(), args.json)
    {
        Ok(value) => value,
        Err(exit) => return exit,
    };
    let prompt_operation_id =
        match parse_cli_operation_id(args.prompt_operation_id.as_deref(), args.json) {
            Ok(value) => value,
            Err(exit) => return exit,
        };
    let generation = match parse_cli_generation(args.generation.as_deref(), args.json) {
        Ok(value) => value,
        Err(exit) => return exit,
    };
    let full_access_approval_id =
        match parse_full_access_approval_id(args.full_access_approval_id.as_deref()) {
            Ok(value) => value,
            Err(message) => {
                return crate::endpoint_commands::report_failure(
                    "invalidField",
                    message,
                    2,
                    args.json,
                );
            }
        };
    if emit_operation_start(&create_operation_id, args.json).is_err() {
        return 3;
    }
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(value) => value,
        Err(_) => return 3,
    };
    runtime.block_on(async move {
        let endpoint_id = match args.endpoint.as_deref() {
            Some(value) => value,
            None => {
                return crate::endpoint_commands::report_failure(
                    "invalidField",
                    "--endpoint is required with --new",
                    2,
                    args.json,
                );
            }
        };
        let endpoint = match resolve_create_endpoint(&directory, endpoint_id).await {
            Ok(value) => value,
            Err(error) => {
                return report_create_client_error(error, &create_operation_id, args.json);
            }
        };
        let provider = match endpoint_has_provider_channel(&directory, &endpoint).await {
            Ok(value) => value,
            Err(error) => {
                return report_create_client_error(error, &create_operation_id, args.json);
            }
        };
        if !provider && args.prompt_operation_id.is_some() {
            return report_uninspectable_codex_operation_id(args.json);
        }
        if provider && emit_operation_start(&prompt_operation_id, args.json).is_err() {
            return 3;
        }
        let creator = match current_session_ref(&endpoint.service_id, args.from.as_deref()) {
            Ok(value) => value,
            Err(message) => {
                return crate::endpoint_commands::report_failure(
                    "invalidField",
                    &message,
                    2,
                    args.json,
                );
            }
        };
        let approver =
            match parse_optional_session_ref(args.approver.as_deref(), "--approver", args.json) {
                Ok(value) => value.or_else(|| Some(creator.clone())),
                Err(exit) => return exit,
            };
        let root_message_id = match args.root_message_id.map(TryInto::try_into).transpose() {
            Ok(value) => value,
            Err(_) => {
                return crate::endpoint_commands::report_failure(
                    "invalidField",
                    "invalid root message ID",
                    2,
                    args.json,
                );
            }
        };
        let access = match args.access {
            Some(ConversationAccess::WriteRestricted) => RouterAccess::WriteRestricted,
            Some(ConversationAccess::WorkspaceWrite) => RouterAccess::WorkspaceWrite,
            None => {
                return crate::endpoint_commands::report_failure(
                    "invalidField",
                    "--access is required with --new",
                    2,
                    args.json,
                );
            }
        };
        let cwd = match args.cwd {
            Some(value) => value,
            None => {
                return crate::endpoint_commands::report_failure(
                    "invalidField",
                    "--cwd is required with --new",
                    2,
                    args.json,
                );
            }
        };
        let message = match text.try_into() {
            Ok(text) => PublicPromptContent::Agent {
                sender: creator.clone(),
                text,
            },
            Err(_) => {
                return crate::endpoint_commands::report_failure(
                    "invalidField",
                    "invalid conversation content",
                    2,
                    args.json,
                );
            }
        };
        let create = ConversationCreateInput {
            work_roots: args.work_roots.clone(),
            operation_id: create_operation_id.clone(),
            endpoint,
            working_directory: cwd,
            access,
            created_by: creator.into(),
            approver: approver.map(Into::into),
            generation,
            model: args.model,
            mode: args.mode,
            effort: args.effort.clone(),
            fast: args.fast,
            fork: None,
            root_message_id,
            full_access_approval_id,
        };
        let timeout = Duration::from_secs(args.timeout_seconds);
        if let Err(error) = ConversationClient::validate_create_input(&create, timeout) {
            return report_create_client_error(error, &create_operation_id, args.json);
        }
        let input = ConversationCreatePromptInput {
            create,
            prompt_operation_id: provider.then_some(prompt_operation_id),
            message,
            prompt_effort: args.effort,
        };
        let access = match crate::caller_token::caller_access(&directory) {
            Ok(access) => access,
            Err(error) => {
                return report_create_client_error(error.into(), &create_operation_id, args.json);
            }
        };
        let cancel = CancellationToken::new();
        let signal = cancel.clone();
        let signal_task = tokio::spawn(async move {
            let _signal = tokio::signal::ctrl_c().await;
            signal.cancel();
        });
        let result = ConversationClient::create_then_prompt(&access, input, timeout, cancel).await;
        signal_task.abort();
        let _joined = signal_task.await;
        match result {
            Ok(outcome) => {
                emit_create_prompt_outcome(&outcome, args.json).map_or(3, |()| match &outcome {
                    ConversationCreatePromptOutcome::CreatePending { .. } => 0,
                    ConversationCreatePromptOutcome::CreatedWithoutSettings { .. } => 4,
                    ConversationCreatePromptOutcome::Prompt { prompt, .. } => {
                        operation_result_exit(prompt)
                    }
                })
            }
            Err(error) => report_create_client_error(error, &create_operation_id, args.json),
        }
    })
}

fn emit_create_prompt_outcome(
    outcome: &ConversationCreatePromptOutcome,
    json_output: bool,
) -> io::Result<()> {
    let encoded = if json_output {
        serde_json::to_string(outcome)
    } else {
        serde_json::to_string_pretty(outcome)
    }
    .map_err(io::Error::other)?;
    writeln!(io::stdout(), "{encoded}")
}

pub(super) fn run_existing_prompt(args: PromptArguments) -> i32 {
    let (directory, text) = match prepare(&args) {
        Ok(value) => value,
        Err(message) => {
            return crate::endpoint_commands::report_failure(
                "invalidField",
                &message,
                2,
                args.json,
            );
        }
    };
    let operation_id = match parse_cli_operation_id(args.operation_id.as_deref(), args.json) {
        Ok(value) => value,
        Err(exit) => return exit,
    };
    let generation = match parse_cli_generation(args.generation.as_deref(), args.json) {
        Ok(value) => value,
        Err(exit) => return exit,
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(value) => value,
        Err(_) => return 3,
    };
    runtime.block_on(async move {
        let target = if let Some(address) = args.to.as_deref() {
            match parse_session_ref(address, "--to", args.json) {
                Ok(value) => value,
                Err(exit) => return exit,
            }
        } else {
            let selected = match conversation_target(&args) {
                Ok(value) => value,
                Err(message) => {
                    return crate::endpoint_commands::report_failure(
                        "invalidField",
                        &message,
                        2,
                        args.json,
                    );
                }
            };
            let endpoint_id: String = selected.endpoint_id().into();
            let endpoint = match resolve_create_endpoint(&directory, &endpoint_id).await {
                Ok(value) => value,
                Err(error) => return report_create_client_error(error, &operation_id, args.json),
            };
            match selected.resolve(&endpoint.service_id) {
                Ok(value) => value,
                Err(_) => {
                    return crate::endpoint_commands::report_failure(
                        "invalidField",
                        "session target belongs to another service",
                        2,
                        args.json,
                    );
                }
            }
        };
        let sender = match current_session_ref(&target.endpoint.service_id, args.from.as_deref()) {
            Ok(value) => value,
            Err(message) => {
                return crate::endpoint_commands::report_failure(
                    "invalidField",
                    &message,
                    2,
                    args.json,
                );
            }
        };
        let approver =
            match parse_optional_session_ref(args.approver.as_deref(), "--approver", args.json) {
                Ok(value) => value,
                Err(exit) => return exit,
            };
        let message = match text.try_into() {
            Ok(text) => PublicPromptContent::Agent {
                sender: sender.clone(),
                text,
            },
            Err(_) => {
                return crate::endpoint_commands::report_failure(
                    "invalidField",
                    "invalid conversation content",
                    2,
                    args.json,
                );
            }
        };
        let client =
            match crate::caller_token::connect_conversation_as_caller(&directory, &target.endpoint)
                .await
            {
                Ok(value) => value,
                Err(error) => return report_create_client_error(error, &operation_id, args.json),
            };
        if matches!(client, ConversationClient::CodexAcp(_)) && args.operation_id.is_some() {
            return report_uninspectable_codex_operation_id(args.json);
        }
        let provider = matches!(client, ConversationClient::ExternalProvider(_));
        if provider && emit_operation_start(&operation_id, args.json).is_err() {
            return 3;
        }
        let input = ConversationPromptInput {
            operation_id: provider.then_some(operation_id.clone()),
            target: target.clone(),
            working_directory: args.cwd,
            requested_by: sender.into(),
            approver: approver.map(Into::into),
            message,
            effort: args.effort,
            generation,
            delivery: args.delivery.message_delivery(),
        };
        let cancel = CancellationToken::new();
        let signal = cancel.clone();
        let signal_task = tokio::spawn(async move {
            let _signal = tokio::signal::ctrl_c().await;
            signal.cancel();
        });
        let prompt = client.prompt(input, Duration::from_secs(args.timeout_seconds), cancel);
        let result = collaboration_client::with_server_wait_reporter(
            crate::endpoint_commands::say_why_it_waits,
            prompt,
        )
        .await;
        signal_task.abort();
        let _joined = signal_task.await;
        match result {
            Ok(outcome) => emit_operation_outcome(&outcome, args.json)
                .map_or(3, |()| operation_result_exit(&outcome)),
            Err(error) => report_create_client_error(error, &operation_id, args.json),
        }
    })
}

pub(super) fn run_load(args: LoadArguments) -> i32 {
    if !args.cwd.is_absolute() {
        return crate::endpoint_commands::report_failure(
            "invalidField",
            "--cwd must be absolute",
            2,
            args.json,
        );
    }
    let directory = match crate::endpoint_commands::resolve_directory(args.service_directory) {
        Ok(value) => value,
        Err(message) => {
            return crate::endpoint_commands::report_failure(
                "invalidField",
                &message,
                2,
                args.json,
            );
        }
    };
    let operation_id = match parse_cli_operation_id(args.operation_id.as_deref(), args.json) {
        Ok(value) => value,
        Err(exit) => return exit,
    };
    let generation = match parse_cli_generation(args.generation.as_deref(), args.json) {
        Ok(value) => value,
        Err(exit) => return exit,
    };
    let target = match parse_session_ref(&args.target, "--target", args.json) {
        Ok(value) => value,
        Err(exit) => return exit,
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(value) => value,
        Err(_) => return 3,
    };
    runtime.block_on(async move {
        let sender =
            match lifecycle::lifecycle_actor(&target.endpoint.service_id, args.from.as_deref()) {
                Ok(value) => value,
                Err(message) => {
                    return crate::endpoint_commands::report_failure(
                        "invalidField",
                        &message,
                        2,
                        args.json,
                    );
                }
            };
        let approver = match args.approver.as_deref() {
            Some(value) => match lifecycle::lifecycle_approver(Some(value), &sender) {
                Ok(value) => Some(value),
                Err(message) => {
                    return crate::endpoint_commands::report_failure(
                        "invalidField",
                        message,
                        2,
                        args.json,
                    );
                }
            },
            None => None,
        };
        let client =
            match crate::caller_token::connect_conversation_as_caller(&directory, &target.endpoint)
                .await
            {
                Ok(value) => value,
                Err(error) => return report_create_client_error(error, &operation_id, args.json),
            };
        if matches!(client, ConversationClient::CodexAcp(_)) && args.operation_id.is_some() {
            return report_uninspectable_codex_operation_id(args.json);
        }
        let provider = matches!(client, ConversationClient::ExternalProvider(_));
        if provider && emit_operation_start(&operation_id, args.json).is_err() {
            return 3;
        }
        let input = ConversationLoadInput {
            operation_id: provider.then_some(operation_id.clone()),
            target: target.clone(),
            working_directory: args.cwd,
            requested_by: sender,
            approver,
            access: match args.access {
                ConversationAccess::WriteRestricted => RouterAccess::WriteRestricted,
                ConversationAccess::WorkspaceWrite => RouterAccess::WorkspaceWrite,
            },
            generation,
        };
        let load = client.load(input, Duration::from_secs(args.timeout_seconds));
        match collaboration_client::with_server_wait_reporter(
            crate::endpoint_commands::say_why_it_waits,
            load,
        )
        .await
        {
            Ok(outcome) => emit_operation_outcome(&outcome, args.json).map_or(3, |()| 0),
            Err(error) => report_create_client_error(error, &operation_id, args.json),
        }
    })
}

pub(super) fn run_cancel(args: CancelArguments) -> i32 {
    let directory = match crate::endpoint_commands::resolve_directory(args.service_directory) {
        Ok(value) => value,
        Err(message) => {
            return crate::endpoint_commands::report_failure(
                "invalidField",
                &message,
                2,
                args.json,
            );
        }
    };
    let operation_id = match parse_cli_operation_id(args.operation_id.as_deref(), args.json) {
        Ok(value) => value,
        Err(exit) => return exit,
    };
    let target_operation_id = match OperationId::try_from(args.target_operation_id) {
        Ok(value) => value,
        Err(_) => {
            return crate::endpoint_commands::report_failure(
                "invalidField",
                "target operation ID must be a canonical lowercase RFC UUIDv7",
                2,
                args.json,
            );
        }
    };
    let generation = match parse_cli_generation(args.generation.as_deref(), args.json) {
        Ok(value) => value,
        Err(exit) => return exit,
    };
    let target = match parse_session_ref(&args.target, "--target", args.json) {
        Ok(value) => value,
        Err(exit) => return exit,
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(value) => value,
        Err(_) => return 3,
    };
    runtime.block_on(async move {
        let sender = match current_session_ref(&target.endpoint.service_id, args.from.as_deref()) {
            Ok(value) => value,
            Err(message) => {
                return crate::endpoint_commands::report_failure(
                    "invalidField",
                    &message,
                    2,
                    args.json,
                );
            }
        };
        let approver =
            match parse_optional_session_ref(args.approver.as_deref(), "--approver", args.json) {
                Ok(value) => value,
                Err(exit) => return exit,
            };
        let input = ConversationCancelInput {
            operation_id: operation_id.clone(),
            target_operation_id,
            target: target.clone(),
            requested_by: sender.into(),
            approver: approver.map(Into::into),
            generation,
        };
        let client =
            match crate::caller_token::connect_conversation_as_caller(&directory, &target.endpoint)
                .await
            {
                Ok(value) => value,
                Err(error) => return report_create_client_error(error, &operation_id, args.json),
            };
        if matches!(client, ConversationClient::ExternalProvider(_))
            && emit_operation_start(&operation_id, args.json).is_err()
        {
            return 3;
        }
        match client.cancel(input).await {
            Ok(submission) => emit_cancel_submission(&submission, args.json).map_or(3, |()| 0),
            Err(error) => report_create_client_error(error, &operation_id, args.json),
        }
    })
}
