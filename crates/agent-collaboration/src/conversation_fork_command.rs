//! Fork through authenticated create, then attach to the destination for the prompt.

use super::super::{
    AcpConversation, CancellationToken, ClientError, ConversationAccess, ConversationClient,
    ConversationClientError, ConversationCreateInput, ConversationCreateOutcome,
    ConversationCreateRequest, ConversationEnd, ConversationOperationResult,
    ConversationPromptRequest, Duration, PromptArguments, PublicPromptContent, RouterAccess, Write,
    conversation_end_exit, conversation_target, current_session_ref, emit_record, io, prepare,
};
use super::reporting::{emit_create_outcome, parse_cli_operation_id, report_create_client_error};
use collaboration_client::{
    CollaborationAccess,
    protocol::{OperationId, SessionRef},
};

pub(in super::super) fn run_fork_prompt(args: PromptArguments) -> i32 {
    if args.prompt_operation_id.is_some() {
        return super::reporting::report_uninspectable_codex_operation_id(args.json);
    }
    let operation_id = match parse_cli_operation_id(args.operation_id.as_deref(), args.json) {
        Ok(operation_id) => operation_id,
        Err(exit) => return exit,
    };
    let (directory, text) = match prepare(&args) {
        Ok(prepared) => prepared,
        Err(error) => {
            return crate::endpoint_commands::report_failure("invalidField", &error, 2, args.json);
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(_) => return 3,
    };
    runtime.block_on(async {
        let cancel = CancellationToken::new();
        let signal = cancel.clone();
        let signal_task = tokio::spawn(async move {
            let _signal = tokio::signal::ctrl_c().await;
            signal.cancel();
        });
        let result =
            fork_and_stream_prompt(&args, &directory, text, operation_id.clone(), cancel).await;
        signal_task.abort();
        let _joined = signal_task.await;
        match result {
            Ok(exit) => exit,
            Err(error) => report_create_client_error(error, &operation_id, args.json),
        }
    })
}

async fn fork_and_stream_prompt(
    args: &PromptArguments,
    directory: &std::path::Path,
    text: String,
    operation_id: collaboration_client::protocol::OperationId,
    cancel: CancellationToken,
) -> Result<i32, ConversationClientError> {
    let local = crate::caller_token::connect_as_caller(directory).await?;
    let source = conversation_target(args)
        .map_err(|_| ConversationClientError::InvalidInput("invalid fork target"))?
        .resolve(&local.identity().service_id)
        .map_err(|_| {
            ConversationClientError::InvalidInput("fork target belongs to another service")
        })?;
    let creator = current_session_ref(&source.endpoint.service_id, args.from.as_deref())
        .map_err(|_| ConversationClientError::InvalidInput("current session identity unavailable; run agent-collaboration whoami --json or pass --from SessionRef JSON"))?;
    let approver = args
        .approver
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|_| ConversationClientError::InvalidInput("invalid --approver SessionRef"))?
        .unwrap_or_else(|| creator.clone());
    let cwd = args
        .cwd
        .clone()
        .ok_or(ConversationClientError::InvalidInput(
            "--cwd is required with --fork",
        ))?;
    let access = match args.access {
        Some(ConversationAccess::WorkspaceWrite) => RouterAccess::WorkspaceWrite,
        Some(ConversationAccess::WriteRestricted) => RouterAccess::WriteRestricted,
        None => {
            return Err(ConversationClientError::InvalidInput(
                "--access is required with --fork",
            ));
        }
    };
    let root_message_id = args
        .root_message_id
        .clone()
        .map(TryInto::try_into)
        .transpose()
        .map_err(|_| ConversationClientError::InvalidInput("invalid root message ID"))?;
    let message = PublicPromptContent::Agent {
        sender: creator.clone(),
        text: text
            .try_into()
            .map_err(|_| ConversationClientError::InvalidInput("invalid conversation content"))?,
    };
    let prompt = ConversationPromptRequest {
        message,
        effort: args.effort.clone(),
        timeout_seconds: args.timeout_seconds,
    };
    prompt.validate()?;
    let caller = crate::caller_token::caller_access(directory)?;
    let client = ConversationClient::connect(&caller, &source.endpoint).await?;
    let request = ConversationCreateInput {
        session_kind: None,
        operation_id: operation_id.clone(),
        endpoint: source.endpoint,
        working_directory: cwd.clone(),
        access,
        created_by: creator.into(),
        approver: Some(approver.into()),
        generation: None,
        model: args.model.clone(),
        effort: args.effort.clone(),
        mode: None,
        fast: None,
        fork: Some(source.session_id),
        root_message_id,
        work_roots: args.work_roots.clone(),
        full_access_approval_id: None,
    };
    let created = client
        .create(request, Duration::from_secs(args.timeout_seconds))
        .await?;
    match created {
        ConversationCreateOutcome::Pending { operation_id } => {
            Ok(report_fork_create_pending(&operation_id, args.json))
        }
        ConversationCreateOutcome::CreatedWithoutSettings { .. } => {
            Ok(emit_create_outcome(&created, args.json).map_or(3, |()| 4))
        }
        ConversationCreateOutcome::Created {
            target,
            operation_id,
            ..
        } => prompt_created_fork(
            args,
            &caller,
            cwd,
            operation_id.clone(),
            target.clone(),
            prompt,
            cancel,
        )
        .await
        .map_err(|source| wrap_after_create(operation_id, target, source)),
    }
}

fn wrap_after_create(
    create_operation_id: OperationId,
    target: SessionRef,
    source: ConversationClientError,
) -> ConversationClientError {
    ConversationClientError::AfterCreate {
        create_operation_id,
        target,
        source: Box::new(source),
    }
}

async fn prompt_created_fork(
    args: &PromptArguments,
    caller: &CollaborationAccess,
    cwd: std::path::PathBuf,
    operation_id: OperationId,
    target: SessionRef,
    prompt: ConversationPromptRequest,
    cancel: CancellationToken,
) -> Result<i32, ConversationClientError> {
    let mut client =
        AcpConversation::connect_with_context(caller, target.endpoint.endpoint_id.clone())
            .await
            .map_err(|error| error.with_known_target(target.clone()))?;
    if client.endpoint() != &target.endpoint {
        return Err(collaboration_client::OperationError::before_dispatch(
            "connect",
            Some(target),
            ClientError::Protocol("fork destination endpoint changed before prompt"),
        )
        .into());
    }
    let selection = ConversationCreateRequest {
        session_kind: None,
        operation_id,
        endpoint: target.endpoint.clone(),
        cwd,
        session: Some(target.session_id.clone()),
        fork: None,
        model: None,
        effort: args.effort.clone(),
        access: None,
        created_by: None,
        approver: None,
        root_message_id: None,
        mode: None,
    };
    let mut emit = |event| emit_record(event, args.json);
    let (target, end) = client
        .open_and_prompt(&selection, prompt, cancel, &mut emit)
        .await
        .map_err(|error| error.with_known_target(target))?;
    if end != ConversationEnd::Detached {
        return Ok(conversation_end_exit(end));
    }
    let outcome = ConversationOperationResult::running_codex_turn(target);
    if let ConversationOperationResult::Running { follow_up, .. } = &outcome
        && !args.json
    {
        let _written = writeln!(io::stderr(), "{follow_up}");
    }
    let output = if args.json {
        serde_json::to_string(&outcome)
    } else {
        serde_json::to_string_pretty(&outcome)
    }
    .map_err(|_| ClientError::Protocol("conversation output encoding failed"))?;
    writeln!(io::stdout(), "{output}").map_err(ClientError::from)?;
    Ok(0)
}

fn report_fork_create_pending(operation_id: &OperationId, json: bool) -> i32 {
    write_fork_create_pending(&mut io::stdout(), &mut io::stderr(), operation_id, json)
}

fn write_fork_create_pending(
    stdout: &mut impl Write,
    stderr: &mut impl Write,
    operation_id: &OperationId,
    json: bool,
) -> i32 {
    let guidance = "the prompt was not sent. Inspect this operation ID before prompting the forked conversation.";
    if json {
        let error = serde_json::json!({"kind":"error","error":{
            "kind":"forkCreatePending","operationId":operation_id,"promptSent":false,
            "message":format!("fork creation is still pending; {guidance}")
        }});
        let _written = writeln!(stdout, "{error}");
    } else {
        let _written = writeln!(
            stderr,
            "fork creation is still pending ({}); {guidance}",
            String::from(operation_id.clone())
        );
    }
    5
}

#[cfg(test)]
#[path = "conversation_fork_command_test.rs"]
mod tests;
