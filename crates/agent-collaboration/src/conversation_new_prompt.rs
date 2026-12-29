use super::{
    CancellationToken, ConversationAccess, ConversationClient, ConversationCreateInput,
    ConversationCreatePromptInput, ConversationCreatePromptOutcome, Duration, PromptArguments,
    PublicPromptContent, RouterAccess, Write, current_session_ref, emit_operation_start,
    endpoint_has_provider_channel, io, operation_result_exit, parse_cli_generation,
    parse_cli_operation_id, parse_full_access_approval_id, parse_optional_session_ref, prepare,
    remote_commands, report_create_client_error, report_uninspectable_codex_operation_id,
    resolve_create_endpoint,
};
pub(in super::super) fn run_new_prompt(args: PromptArguments) -> i32 {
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
        let provider = if args.target_machine_id.is_some() {
            true
        } else {
            match endpoint_has_provider_channel(&directory, &endpoint).await {
                Ok(value) => value,
                Err(error) => {
                    return report_create_client_error(error, &create_operation_id, args.json);
                }
            }
        };
        if !provider && args.prompt_operation_id.is_some() {
            return report_uninspectable_codex_operation_id(args.json);
        }
        if provider && emit_operation_start(&prompt_operation_id, args.json).is_err() {
            return 3;
        }
        let remote_client = if args.target_machine_id.is_some() {
            match crate::caller_token::connect_as_caller(&directory).await {
                Ok(client) => Some(client),
                Err(error) => {
                    return report_create_client_error(
                        error.into(),
                        &create_operation_id,
                        args.json,
                    );
                }
            }
        } else {
            None
        };
        let service = remote_client
            .as_ref()
            .map_or(&endpoint.service_id, |client| &client.identity().service_id);
        let creator = match current_session_ref(service, args.from.as_deref()) {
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
            session_kind: args.session_kind,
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
        if let (Some(machine), Some(client)) = (args.target_machine_id, remote_client) {
            if let Err(error) = ConversationClient::validate_remote_create_input(
                &create,
                &client.identity().service_id,
                timeout,
            ) {
                return report_create_client_error(error, &create_operation_id, args.json);
            }
            let input = ConversationCreatePromptInput {
                create,
                prompt_operation_id: Some(prompt_operation_id),
                message,
                prompt_effort: None,
            };
            return remote_commands::created(
                ConversationClient::create_and_prompt_on_machine(
                    &client, &machine, &input, timeout,
                )
                .await,
                args.json,
            );
        }
        if let Err(error) = ConversationClient::validate_create_input(&create, timeout) {
            return report_create_client_error(error, &create_operation_id, args.json);
        }
        let input = ConversationCreatePromptInput {
            create,
            prompt_operation_id: provider.then_some(prompt_operation_id),
            message,
            // A hosted program takes its effort from the create; only a Codex prompt has its own.
            prompt_effort: args.effort.filter(|_| !provider),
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
