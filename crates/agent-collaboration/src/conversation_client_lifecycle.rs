//! Provider-only lifecycle commands with durable operation IDs.

use super::{
    CloseArguments, CollaborationClient, ConversationAccess, ConversationClientError,
    LoadArguments, OperationId, RouterAccess, Write, current_session_ref, emit_operation_start, io,
    parse_cli_generation, parse_cli_operation_id, parse_session_ref, report_create_client_error,
};
use collaboration_client::protocol::{
    ConversationCloseRequest, ConversationOperationWaitRequest, ConversationReopenRequest,
    ConversationResumeRequest, PositiveSeconds, ProviderIdentity, ProviderRequestedPolicy,
    ProviderWorkingDirectory,
};

pub(crate) fn run_resume(args: LoadArguments) -> i32 {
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
    let working_directory = match ProviderWorkingDirectory::try_from(args.cwd.display().to_string())
    {
        Ok(value) => value,
        Err(_) => {
            return crate::endpoint_commands::report_failure(
                "invalidField",
                "invalid --cwd",
                2,
                args.json,
            );
        }
    };
    let timeout = match u32::try_from(args.timeout_seconds)
        .ok()
        .and_then(|value| PositiveSeconds::try_from(value).ok())
    {
        Some(value) => value,
        None => {
            return crate::endpoint_commands::report_failure(
                "invalidField",
                "invalid timeout",
                2,
                args.json,
            );
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(value) => value,
        Err(_) => return 3,
    };
    runtime.block_on(async move {
        let requested_by = match lifecycle_actor(&target.endpoint.service_id, args.from.as_deref())
        {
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
        let approver = match lifecycle_approver(args.approver.as_deref(), &requested_by) {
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
        let mut client = match crate::caller_token::connect_as_caller(&directory).await {
            Ok(value) => value,
            Err(error) => {
                return report_create_client_error(
                    ConversationClientError::Client(error),
                    &operation_id,
                    args.json,
                );
            }
        };
        if emit_operation_start(&operation_id, args.json).is_err() {
            return 3;
        }
        let result = client
            .resume_provider_conversation(ConversationResumeRequest {
                operation_id: operation_id.clone(),
                target,
                generation,
                working_directory,
                requested_by,
                approver,
                requested_policy: ProviderRequestedPolicy {
                    access: match args.access {
                        ConversationAccess::WriteRestricted => RouterAccess::WriteRestricted,
                        ConversationAccess::WorkspaceWrite => RouterAccess::WorkspaceWrite,
                    },
                },
            })
            .await;
        match result {
            Ok(_) => report_wait(&mut client, operation_id, timeout, args.json).await,
            Err(error) => report_create_client_error(
                ConversationClientError::Client(error),
                &operation_id,
                args.json,
            ),
        }
    })
}

enum SavedStateCommand {
    Close,
    Reopen,
}

pub(crate) fn run_close(args: CloseArguments) -> i32 {
    run_saved_state_command(args, SavedStateCommand::Close)
}

pub(crate) fn run_reopen(args: CloseArguments) -> i32 {
    run_saved_state_command(args, SavedStateCommand::Reopen)
}

fn run_saved_state_command(args: CloseArguments, command: SavedStateCommand) -> i32 {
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
    let Some(address) = args.target.or(args.address) else {
        return crate::endpoint_commands::report_failure(
            "invalidField",
            "supply a target",
            2,
            args.json,
        );
    };
    if let Some(machine) = args.target_machine_id {
        use collaboration_client::protocol::remote_sessions::RemoteSessionAction;
        let action = match command {
            SavedStateCommand::Close => RemoteSessionAction::Close,
            SavedStateCommand::Reopen => RemoteSessionAction::Reopen,
        };
        let target = match crate::session_target_arguments::remote_address(machine, &address) {
            Ok(target) => target,
            Err(error) => {
                return crate::endpoint_commands::report_failure(
                    "invalidField",
                    error,
                    2,
                    args.json,
                );
            }
        };
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return 3;
        };
        return runtime.block_on(super::remote_commands::control(
            &directory,
            action,
            target,
            operation_id,
            args.from.as_deref(),
            args.json,
        ));
    }
    let target = match parse_session_ref(&address, "--target", args.json) {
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
        let requested_by =
            match saved_state_actor(&target.endpoint.service_id, args.from.as_deref()).await {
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
        let approver = match lifecycle_approver(args.approver.as_deref(), &requested_by) {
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
        let mut client = match crate::caller_token::connect_as_caller(&directory).await {
            Ok(value) => value,
            Err(error) => {
                return report_create_client_error(
                    ConversationClientError::Client(error),
                    &operation_id,
                    args.json,
                );
            }
        };
        if emit_operation_start(&operation_id, args.json).is_err() {
            return 3;
        }
        let result = match command {
            SavedStateCommand::Close => {
                client
                    .close_provider_conversation(ConversationCloseRequest {
                        operation_id: operation_id.clone(),
                        target,
                        generation,
                        requested_by,
                        approver,
                    })
                    .await
            }
            SavedStateCommand::Reopen => {
                client
                    .reopen_provider_conversation(ConversationReopenRequest {
                        operation_id: operation_id.clone(),
                        target,
                        generation,
                        requested_by,
                        approver,
                    })
                    .await
            }
        };
        match result {
            Ok(_) => {
                report_wait(
                    &mut client,
                    operation_id,
                    PositiveSeconds::DEFAULT_SUMMARY_TIMEOUT,
                    args.json,
                )
                .await
            }
            Err(error) => report_create_client_error(
                ConversationClientError::Client(error),
                &operation_id,
                args.json,
            ),
        }
    })
}

async fn saved_state_actor(
    service_id: &collaboration_client::protocol::UuidIdentity,
    from: Option<&str>,
) -> Result<ProviderIdentity, String> {
    if from.is_some() {
        return lifecycle_actor(service_id, from);
    }
    use crate::current_session_identity::{
        CurrentSessionIdentityError, read_creator_session_identity,
    };
    match read_creator_session_identity() {
        Ok(actor) => actor.session_ref(service_id).map(Into::into),
        Err(CurrentSessionIdentityError::Missing) => collaboration_client::resolve_owner_human_id()
            .await
            .map(|human_id| ProviderIdentity::Human { human_id })
            .map_err(|error| error.to_string()),
        Err(error) => Err(error.to_string()),
    }
}

async fn report_wait(
    client: &mut CollaborationClient,
    operation_id: OperationId,
    timeout_seconds: PositiveSeconds,
    json_output: bool,
) -> i32 {
    let result = client
        .wait_for_provider_conversation_operation(ConversationOperationWaitRequest {
            operation_id: operation_id.clone(),
            timeout_seconds,
        })
        .await;
    match result {
        Ok(result) => {
            let encoded = if json_output {
                serde_json::to_string(&result)
            } else {
                serde_json::to_string_pretty(&result)
            };
            match encoded {
                Ok(encoded) if writeln!(io::stdout(), "{encoded}").is_ok() => 0,
                _ => 3,
            }
        }
        Err(error) => report_create_client_error(
            ConversationClientError::Client(error),
            &operation_id,
            json_output,
        ),
    }
}

pub(super) fn lifecycle_actor(
    service_id: &collaboration_client::protocol::UuidIdentity,
    actor: Option<&str>,
) -> Result<ProviderIdentity, String> {
    match actor {
        Some(actor) => serde_json::from_str(actor)
            .map_err(|_| "--from must be a SessionRef or Human identity JSON".into()),
        None => current_session_ref(service_id, None).map(Into::into),
    }
}

pub(super) fn lifecycle_approver(
    approver: Option<&str>,
    default: &ProviderIdentity,
) -> Result<ProviderIdentity, &'static str> {
    match approver {
        Some(approver) => serde_json::from_str(approver)
            .map_err(|_| "--approver must be a SessionRef or Human identity JSON"),
        None => Ok(default.clone()),
    }
}
