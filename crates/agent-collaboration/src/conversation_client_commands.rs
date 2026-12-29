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

#[path = "conversation_create_command.rs"]
mod create_command;
pub(super) use create_command::run_create;
#[path = "conversation_new_prompt.rs"]
mod new_prompt;
pub(super) use new_prompt::run_new_prompt;
#[path = "remote_conversation_commands.rs"]
mod remote_commands;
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
        if let Some(machine) = args.target_machine_id.clone() {
            return remote_commands::prompt(&directory, &args, text, machine, operation_id).await;
        }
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
