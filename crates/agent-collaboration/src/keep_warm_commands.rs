#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Runs one prompt-cache keep-warm tool on the Router's coordination socket.
use crate::{
    current_session_identity::{CurrentSessionIdentityError, read_caller_session_identity},
    endpoint_commands::resolve_directory,
};
use clap::Parser;
use collaboration_client::{
    ClientError,
    switchboard_coordination_ports::keep_warm_tools::{
        KeepWarmSetOutput, KeepWarmToolRefusal, KeepWarmToolResult, MessageCallerRefusal,
        SessionId, keep_warm_clear_text, keep_warm_effective_text, keep_warm_list_text,
        keep_warm_set_text, keep_warm_toggle_text,
    },
};
use serde::Serialize;
use std::{ffi::OsString, io::Write};

#[path = "keep_warm_command_arguments.rs"]
mod keep_warm_command_arguments;
use keep_warm_command_arguments::{KeepWarmArguments, KeepWarmCall};

pub fn is_keep_warm_command(arguments: &[OsString]) -> bool {
    arguments.first().is_some_and(|group| group == "keep-warm")
}

pub fn run_keep_warm_command(arguments: Vec<OsString>) -> i32 {
    let json = arguments
        .iter()
        .take_while(|argument| *argument != "--")
        .any(|argument| argument == "--json");
    let args = match KeepWarmArguments::try_parse_from(arguments) {
        Ok(args) => args,
        Err(error) if !error.use_stderr() => {
            let _ = error.print();
            return 0;
        }
        Err(error) => {
            return report_refusal(
                KeepWarmToolRefusal::InvalidArguments {
                    detail: error.to_string(),
                },
                json,
                2,
            );
        }
    };
    let call = match caller().and_then(|caller| args.operation.prepare(caller)) {
        Ok(call) => call,
        Err(refusal) => return report_refusal(refusal, args.json, 2),
    };
    let Ok(directory) = resolve_directory(args.service_directory) else {
        return report_refusal(
            KeepWarmToolRefusal::InvalidArguments {
                detail: "invalid --service-directory".to_owned(),
            },
            args.json,
            2,
        );
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return report_refusal(KeepWarmToolRefusal::TransportUnavailable {}, args.json, 3);
    };
    let is_write = call.is_write();
    runtime.block_on(async {
        let client = match crate::caller_token::connect_as_caller(&directory).await {
            Ok(client) => client,
            Err(_) => {
                return report_refusal(KeepWarmToolRefusal::TransportUnavailable {}, args.json, 3);
            }
        };
        match call {
            KeepWarmCall::Set(input) => match client.keep_warm_set(input).await {
                Ok(result) => report(&result, keep_warm_set_text(&result), args.json, 3),
                Err(error) => report_client_error(&error, is_write, args.json),
            },
            KeepWarmCall::Clear(input) => match client.keep_warm_clear(input).await {
                Ok(result) => report(&result, keep_warm_clear_text(&result), args.json, 3),
                Err(error) => report_client_error(&error, is_write, args.json),
            },
            KeepWarmCall::List(input) => match client.keep_warm_list(input).await {
                Ok(result) => report(&result, keep_warm_list_text(&result), args.json, 3),
                Err(error) => report_client_error(&error, is_write, args.json),
            },
            KeepWarmCall::Effective(input) => match client.keep_warm_effective(input).await {
                Ok(result) => report(&result, keep_warm_effective_text(&result), args.json, 3),
                Err(error) => report_client_error(&error, is_write, args.json),
            },
            KeepWarmCall::Toggle(input) => match client.keep_warm_toggle(input).await {
                Ok(result) => report(&result, keep_warm_toggle_text(&result), args.json, 3),
                Err(error) => report_client_error(&error, is_write, args.json),
            },
        }
    })
}

fn caller() -> Result<SessionId, KeepWarmToolRefusal> {
    let identity = read_caller_session_identity().map_err(|error| match error {
        CurrentSessionIdentityError::Missing => KeepWarmToolRefusal::Caller {
            reason: MessageCallerRefusal::CallerRequired,
        },
        CurrentSessionIdentityError::Ambiguous { .. }
        | CurrentSessionIdentityError::NotUnicode { .. }
        | CurrentSessionIdentityError::OverrideWithoutEndpoint => {
            KeepWarmToolRefusal::InvalidArguments {
                detail: "caller session identity environment variable is ambiguous or invalid"
                    .to_owned(),
            }
        }
    })?;
    identity
        .session_id
        .parse()
        .map_err(|_| KeepWarmToolRefusal::InvalidArguments {
            detail: "caller session identity is not a valid session id".to_owned(),
        })
}

fn report_client_error(error: &ClientError, is_write: bool, json: bool) -> i32 {
    let refusal = match error {
        ClientError::Timeout | ClientError::Transport(_) | ClientError::Protocol(_) if is_write => {
            KeepWarmToolRefusal::AnswerLost {
                operation_may_have_committed: true,
            }
        }
        ClientError::Timeout
        | ClientError::Transport(_)
        | ClientError::Protocol(_)
        | ClientError::InvalidRequest(_)
        | ClientError::UnsupportedCapability(_)
        | ClientError::Discovery { .. }
        | ClientError::Rejected { .. }
        | ClientError::Overloaded { .. } => KeepWarmToolRefusal::TransportUnavailable {},
    };
    report_refusal(refusal, json, 3)
}

fn report_refusal(refusal: KeepWarmToolRefusal, json: bool, exit: i32) -> i32 {
    let result: KeepWarmToolResult<KeepWarmSetOutput> = KeepWarmToolResult::Refused(refusal);
    let text = keep_warm_set_text(&result);
    report(&result, text, json, exit)
}

fn report<T: Serialize>(
    result: &KeepWarmToolResult<T>,
    text: String,
    json: bool,
    failure_exit: i32,
) -> i32 {
    let mut stdout = std::io::stdout().lock();
    let printed = if json {
        serde_json::to_writer(&mut stdout, result).is_ok() && writeln!(stdout).is_ok()
    } else {
        writeln!(stdout, "{text}").is_ok()
    };
    if !printed {
        return 5;
    }
    match result {
        KeepWarmToolResult::Returned(_) => 0,
        KeepWarmToolResult::Refused(_) => failure_exit,
    }
}

#[cfg(test)]
#[path = "keep_warm_commands_test.rs"]
mod tests;
