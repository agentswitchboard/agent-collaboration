#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Runs one parent-session approval tool on the Router's coordination socket
//! (`approvals/DEL-15`). It connects as the calling session, presenting that session's Hop 1
//! bearer token (`SWITCHBOARD_MCP_BEARER_TOKEN`, or the token `codex-router session admit`
//! wrote); the Router refuses an approval call without one. Output never carries the token.
use crate::{
    current_session_identity::{CurrentSessionIdentityError, read_caller_session_identity},
    endpoint_commands::resolve_directory,
};
use collaboration_client::switchboard_coordination_ports::approval_tools::{
    ApprovalToolRefusal, ApprovalToolResult, SessionId, approval_decide_text, approval_list_text,
    approval_pass_on_text, approval_read_text,
};
use collaboration_client::{ClientError, CollaborationClient};
use serde::Serialize;
use std::{ffi::OsString, io::Write};

#[path = "approval_command_arguments.rs"]
mod approval_command_arguments;
use approval_command_arguments::{ApprovalArguments, ApprovalCall};

pub fn is_approval_command(arguments: &[OsString]) -> bool {
    arguments.first().is_some_and(|group| group == "approval")
}

pub fn run_approval_command(arguments: Vec<OsString>) -> i32 {
    let args = match crate::automation_argument_feedback::parse_arguments::<ApprovalArguments>(
        arguments,
    ) {
        Ok(args) => args,
        Err(exit) => return exit,
    };
    let call = match caller().and_then(|caller| args.operation.prepare(caller)) {
        Ok(call) => call,
        Err(refusal) => return report_refusal(refusal, args.json, 2),
    };
    let Ok(directory) = resolve_directory(args.service_directory) else {
        return report_refusal(ApprovalToolRefusal::InvalidArguments, args.json, 2);
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return report_refusal(ApprovalToolRefusal::TransportUnavailable, args.json, 3);
    };
    let result = runtime.block_on(async {
        let client = crate::caller_token::connect_as_caller(&directory).await?;
        call.execute(&client, args.json).await
    });
    match result {
        Ok(exit) => exit,
        Err(error) => report_refusal(client_refusal(&error), args.json, 3),
    }
}

/// The calling session, when its harness names one. With a bearer token the Router binds the
/// call to the token's own session, so a shell without a session identity still works.
fn caller() -> Result<Option<SessionId>, ApprovalToolRefusal> {
    match read_caller_session_identity() {
        Ok(identity) => identity
            .session_id
            .parse()
            .map(Some)
            .map_err(|_| ApprovalToolRefusal::InvalidCaller),
        Err(CurrentSessionIdentityError::Missing) => Ok(None),
        Err(
            CurrentSessionIdentityError::Ambiguous { .. }
            | CurrentSessionIdentityError::NotUnicode { .. }
            | CurrentSessionIdentityError::OverrideWithoutEndpoint,
        ) => Err(ApprovalToolRefusal::InvalidCaller),
    }
}

/// The Hop 1 gate answers with its own structured refusal; every other client failure is a
/// transport failure. The token is never part of either.
fn client_refusal(error: &ClientError) -> ApprovalToolRefusal {
    let gate_refusal = if let ClientError::Rejected {
        data: Some(data), ..
    } = error
    {
        data.get("kind").and_then(serde_json::Value::as_str)
    } else if let ClientError::Protocol(message) = error
        && message.contains("bearer token")
    {
        Some("authenticationRequired")
    } else {
        None
    };
    match gate_refusal {
        Some("authenticationRequired") => ApprovalToolRefusal::AuthenticationRequired,
        Some("callerMismatch") => ApprovalToolRefusal::InvalidCaller,
        _ => ApprovalToolRefusal::TransportUnavailable,
    }
}

impl ApprovalCall {
    async fn execute(self, client: &CollaborationClient, json: bool) -> Result<i32, ClientError> {
        Ok(match self {
            Self::List(args) => {
                let result = client.approval_list(args).await?;
                report(&result, json, || approval_list_text(&result))
            }
            Self::Read(args) => {
                let result = client.approval_read(args).await?;
                report(&result, json, || approval_read_text(&result))
            }
            Self::Decide(args) => {
                let result = client.approval_decide(args).await?;
                report(&result, json, || approval_decide_text(&result))
            }
            Self::PassOn(args) => {
                let result = client.approval_pass_on(args).await?;
                report(&result, json, || approval_pass_on_text(&result))
            }
        })
    }
}

fn report_refusal(refusal: ApprovalToolRefusal, json: bool, exit: i32) -> i32 {
    let text = refusal.to_string();
    let result = ApprovalToolResult::<()>::Refused(refusal);
    match report(&result, json, || text) {
        5 => 5,
        _ => exit,
    }
}

/// Prints one result and answers the exit code: 0 for Central's answer, 3 for a refusal,
/// 5 when stdout could not be written.
fn report<Reply: Serialize>(
    result: &ApprovalToolResult<Reply>,
    json: bool,
    text: impl FnOnce() -> String,
) -> i32 {
    let mut stdout = std::io::stdout().lock();
    let printed = if json {
        serde_json::to_writer(&mut stdout, result).is_ok() && writeln!(stdout).is_ok()
    } else {
        writeln!(stdout, "{}", text()).is_ok()
    };
    if !printed {
        return 5;
    }
    match result {
        ApprovalToolResult::Returned(_) => 0,
        ApprovalToolResult::Refused(_) => 3,
    }
}

#[cfg(test)]
#[path = "approval_commands_test.rs"]
mod tests;
