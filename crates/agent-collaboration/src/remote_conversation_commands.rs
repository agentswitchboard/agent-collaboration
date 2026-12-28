//! Remote conversation CLI calls use the local caller's token and an enrolled Mac address.
use super::{ClientError, Duration, OperationId, PromptArguments, current_session_ref};
use collaboration_client::{
    ConversationCreatePromptOutcome, RemoteCreatePromptResult,
    protocol::remote_sessions::{
        MachineId, RemoteControlResult, RemotePromptInput, RemotePromptResult, RemoteSessionAction,
        SavedSessionState, SessionRef,
    },
};
use std::path::Path;

fn invalid(message: &str, json: bool) -> i32 {
    crate::endpoint_commands::report_failure("invalidField", message, 2, json)
}
fn encoded(result: &impl serde::Serialize) -> i32 {
    match serde_json::to_string(result) {
        Ok(value) => {
            println!("{value}");
            0
        }
        Err(_) => 3,
    }
}
fn rejected(error: ClientError, json: bool) -> i32 {
    if let ClientError::Rejected {
        data: Some(data), ..
    } = &error
    {
        if json {
            encoded(data);
        } else {
            eprintln!(
                "{}",
                data.get("message")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("Remote session request refused")
            );
            if let Some(id) = data.get("createOperationId") {
                eprintln!(
                    "Create operation {id}, target {}",
                    data.get("target").unwrap_or(&serde_json::Value::Null)
                );
            }
        }
        return 4;
    }
    crate::endpoint_commands::report_failure("unavailable", &error.to_string(), 3, json)
}
fn render_prompt(answer: &RemotePromptResult, json: bool) -> i32 {
    if json {
        return encoded(answer);
    }
    match answer {
        RemotePromptResult::RemoteCompleted { response, .. } => println!("{response}"),
        RemotePromptResult::RemotePending { operation_id, .. } => println!(
            "Still running. Repeat the prompt with --operation-id {}",
            operation_id.as_str()
        ),
        RemotePromptResult::RemoteSteered { turn_approver, .. } => {
            println!("Joined the running turn.");
            if let Some(actor) = turn_approver {
                println!("Turn approver {actor}");
            }
        }
    }
    0
}
pub(super) fn created(outcome: Result<RemoteCreatePromptResult, ClientError>, json: bool) -> i32 {
    match outcome {
        Ok(RemoteCreatePromptResult::Prompt(answer)) => render_prompt(&answer, json),
        Ok(RemoteCreatePromptResult::Create(result)) => {
            let status = encoded(&result);
            if matches!(
                result,
                ConversationCreatePromptOutcome::CreatedWithoutSettings { .. }
            ) {
                4
            } else {
                status
            }
        }
        Err(error) => rejected(error, json),
    }
}
pub(super) async fn prompt(
    directory: &Path,
    args: &PromptArguments,
    text: String,
    machine: MachineId,
    operation_id: OperationId,
) -> i32 {
    let target = match crate::session_target_arguments::remote_address(
        machine,
        args.to.as_deref().unwrap_or_default(),
    ) {
        Ok(target) => target,
        Err(error) => return invalid(error, args.json),
    };
    let client = match crate::caller_token::connect_as_caller(directory).await {
        Ok(client) => client,
        Err(error) => return rejected(error, args.json),
    };
    let caller = match current_session_ref(&client.identity().service_id, args.from.as_deref()) {
        Ok(caller) => caller,
        Err(message) => return invalid(&message, args.json),
    };
    let Ok(text) = text.try_into() else {
        return invalid("invalid conversation content", args.json);
    };
    let request = RemotePromptInput {
        operation_id,
        target,
        text,
        effort: args.effort.clone(),
        delivery: args.delivery.message_delivery(),
    };
    match client
        .prompt_on_machine(&request, &caller, Duration::from_secs(args.timeout_seconds))
        .await
    {
        Ok(answer) => render_prompt(&answer, args.json),
        Err(error) => rejected(error, args.json),
    }
}
pub(super) async fn control(
    directory: &Path,
    action: RemoteSessionAction,
    target: SessionRef,
    operation: OperationId,
    from: Option<&str>,
    json: bool,
) -> i32 {
    let client = match crate::caller_token::connect_as_caller(directory).await {
        Ok(client) => client,
        Err(error) => return rejected(error, json),
    };
    let caller = match current_session_ref(&client.identity().service_id, from) {
        Ok(caller) => caller,
        Err(message) => return invalid(&message, json),
    };
    match client
        .control_on_machine(action, &target, &operation, &caller)
        .await
    {
        Ok(answer) if json => encoded(&answer),
        Ok(RemoteControlResult::RemoteSaved {
            state,
            target_notified,
            ..
        }) => {
            let standing = match state {
                SavedSessionState::Closed { .. } => "closed",
                SavedSessionState::Open {} => "open",
            };
            println!(
                "Saved {standing} for {} on {}.",
                target.session_id, target.machine_id
            );
            if !target_notified {
                println!("The target Mac has not confirmed the change yet.");
            }
            0
        }
        Err(error) => rejected(error, json),
    }
}
