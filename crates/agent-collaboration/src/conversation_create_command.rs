use super::{
    ClientError, CodexGeneration, ConversationAccess, ConversationActor, ConversationClient,
    ConversationCreateInput, ConversationCreateOutcome, CreateArguments, Duration, OperationEffect,
    OperationId, RouterAccess, SessionId, current_session_ref, emit_create_outcome,
    emit_create_start, operation_failure_from_client_error, parse_full_access_approval_id,
    report_conversation_failure, report_create_client_error, resolve_create_endpoint,
    validate_choice_value, validate_create_endpoint_options,
};
pub(in super::super) fn run_create(args: CreateArguments) -> i32 {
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
            session_kind: args.session_kind,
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
