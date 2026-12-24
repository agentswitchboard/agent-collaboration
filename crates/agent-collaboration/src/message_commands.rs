use std::{ffi::OsString, io::Write, path::PathBuf};

use clap::{Args, Parser, Subcommand};
use collaboration_client::{
    ClientError,
    central_tool_port::MessageCallerRefusal,
    switchboard_coordination_ports::message_tools::{
        MessageInboxArguments, MessageSendArguments, MessageSendOutcome, MessageStatusArguments,
        MessageToolRefusal, MessageToolResult, MessageWriteStatus, SessionId, message_inbox_text,
        message_send_text, message_status_text,
    },
};

use crate::{
    current_session_identity::read_caller_session_identity, endpoint_commands::resolve_directory,
};

#[derive(Parser)]
#[command(
    name = "agent-collaboration message",
    bin_name = "agent-collaboration message",
    arg_required_else_help = true
)]
struct MessageArguments {
    #[command(subcommand)]
    operation: MessageCommand,
    #[arg(long, global = true)]
    json: bool,
    #[arg(long, global = true)]
    service_directory: Option<PathBuf>,
}

#[derive(Subcommand)]
enum MessageCommand {
    /// Send a direct message to another session.
    Send(SendArguments),
    /// Check delivery status for a sent message request.
    Status(StatusArguments),
    /// Read messages delivered to this session.
    Inbox(InboxArguments),
}

#[derive(Args)]
struct SendArguments {
    #[arg(long)]
    to: String,
    #[arg(long)]
    body: String,
    #[arg(long)]
    request_id: Option<String>,
}

#[derive(Args)]
struct StatusArguments {
    #[arg(long)]
    request_id: String,
}

#[derive(Args)]
struct InboxArguments {
    #[arg(long)]
    limit: Option<u16>,
    #[arg(long)]
    message_id: Option<String>,
    #[arg(long)]
    link: Option<String>,
}

enum PreparedMessageCommand {
    Send(MessageSendArguments),
    Status(MessageStatusArguments),
    Inbox(MessageInboxArguments),
}

impl MessageCommand {
    fn prepare(self) -> Result<PreparedMessageCommand, MessageToolRefusal> {
        let caller = || -> Result<SessionId, MessageToolRefusal> {
            read_caller_session_identity()
                .map_err(|error| match error {
                    crate::current_session_identity::CurrentSessionIdentityError::Missing => {
                        MessageToolRefusal::Caller(MessageCallerRefusal::CallerRequired)
                    }
                    crate::current_session_identity::CurrentSessionIdentityError::Ambiguous {
                        ..
                    }
                    | crate::current_session_identity::CurrentSessionIdentityError::NotUnicode {
                        ..
                    }
                    | crate::current_session_identity::CurrentSessionIdentityError::OverrideWithoutEndpoint => MessageToolRefusal::InvalidCaller,
                })?
                .session_id
                .parse()
                .map_err(|_| MessageToolRefusal::InvalidCaller)
        };
        match self {
            Self::Send(args) => Ok(PreparedMessageCommand::Send(MessageSendArguments {
                to: serde_json::from_str(&args.to)
                    .map_err(|_| MessageToolRefusal::InvalidAddress)?,
                body: args
                    .body
                    .try_into()
                    .map_err(|_| MessageToolRefusal::InvalidBody)?,
                request_id: args
                    .request_id
                    .as_deref()
                    .map(str::parse)
                    .transpose()
                    .map_err(|_| MessageToolRefusal::InvalidRequestId)?,
                caller_session_id: Some(caller()?),
            })),
            Self::Status(args) => Ok(PreparedMessageCommand::Status(MessageStatusArguments {
                request_id: args
                    .request_id
                    .parse()
                    .map_err(|_| MessageToolRefusal::InvalidRequestId)?,
                caller_session_id: Some(caller()?),
            })),
            Self::Inbox(args) => Ok(PreparedMessageCommand::Inbox(MessageInboxArguments {
                caller_session_id: Some(caller()?),
                limit: args.limit,
                message_id: args
                    .message_id
                    .as_deref()
                    .map(str::parse)
                    .transpose()
                    .map_err(|_| MessageToolRefusal::InvalidArguments)?,
                link: args.link,
            })),
        }
    }
}

/// Whether the CLI arguments name a Fleet message command or `message` help.
pub fn is_message_command(arguments: &[OsString]) -> bool {
    arguments.first().is_some_and(|group| group == "message")
        && arguments.get(1).is_none_or(|verb| {
            verb == "--help"
                || verb == "-h"
                || verb == "help"
                || verb == "send"
                || verb == "status"
                || verb == "inbox"
        })
}

/// Runs a Fleet message command through the collaboration API socket.
pub fn run_message_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<MessageArguments>(arguments) {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    let command = match args.operation.prepare() {
        Ok(command) => command,
        Err(refusal) => return report_send(MessageToolResult::Refused(refusal), args.json, 2),
    };
    let Ok(directory) = resolve_directory(args.service_directory) else {
        return report_send(
            MessageToolResult::Refused(MessageToolRefusal::InvalidArguments),
            args.json,
            2,
        );
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return report_transport(args.json);
    };
    runtime.block_on(async {
        let client = match crate::caller_token::connect_as_caller(&directory).await {
            Ok(client) => client,
            Err(error) => return report_client_error(&error, args.json),
        };
        match command {
            PreparedMessageCommand::Send(input) => match client.message_send(input).await {
                Ok(result) => report_send(result, args.json, 3),
                Err(error) => report_client_error(&error, args.json),
            },
            PreparedMessageCommand::Status(input) => match client.message_status(input).await {
                Ok(result) => report_status(result, args.json),
                Err(error) => report_client_error(&error, args.json),
            },
            PreparedMessageCommand::Inbox(input) => match client.message_inbox(input).await {
                Ok(result) => report(&result, args.json, 3, || message_inbox_text(&result)),
                Err(error) => report_client_error(&error, args.json),
            },
        }
    })
}

fn format_client_error_diagnostic(error: &ClientError) -> String {
    use crate::permission_diagnostic_reporting::{human_diagnostic_text, human_overload_text};

    if let Some(diagnostic) = error.permission_diagnostic() {
        return human_diagnostic_text(&diagnostic);
    }
    let unavailable = MessageToolRefusal::TransportUnavailable;
    match error {
        ClientError::Timeout => {
            format!("{error}. Check `agent-collaboration message status` before retrying a send.")
        }
        // Neither server-provided overload copy nor nested I/O text is trusted output.
        ClientError::Overloaded { .. } => human_overload_text(&error.to_string()),
        ClientError::Transport(source) => format!(
            "{unavailable} (collaboration API transport failed: {})",
            source.kind()
        ),
        ClientError::Discovery { stage, source } => format!(
            "{unavailable} (collaboration API discovery failed at {stage}: {})",
            source.kind()
        ),
        ClientError::Protocol(detail) => format!("{unavailable} ({detail})"),
        ClientError::Rejected { .. }
        | ClientError::UnsupportedCapability(_)
        | ClientError::InvalidRequest(_) => format!("{unavailable} ({error})"),
    }
}

fn report_client_error(error: &ClientError, json: bool) -> i32 {
    let diagnostic = format_client_error_diagnostic(error);
    if json {
        let _ = writeln!(
            std::io::stderr().lock(),
            "agent-collaboration message: {diagnostic}"
        );
    }
    report(
        &MessageToolResult::<MessageSendOutcome>::Refused(MessageToolRefusal::TransportUnavailable),
        json,
        3,
        || diagnostic,
    )
}

fn report_transport(machine_output: bool) -> i32 {
    report_send(
        MessageToolResult::Refused(MessageToolRefusal::TransportUnavailable),
        machine_output,
        3,
    )
}

fn report_send(value: MessageToolResult<MessageSendOutcome>, json: bool, failure_exit: i32) -> i32 {
    report(&value, json, failure_exit, || message_send_text(&value))
}

fn report_status(value: MessageToolResult<MessageWriteStatus>, json: bool) -> i32 {
    report(&value, json, 3, || message_status_text(&value))
}

fn report<Value: serde::Serialize>(
    value: &MessageToolResult<Value>,
    json: bool,
    failure_exit: i32,
    text: impl FnOnce() -> String,
) -> i32 {
    let mut stdout = std::io::stdout().lock();
    let printed = if json {
        serde_json::to_writer(&mut stdout, value).is_ok() && writeln!(stdout).is_ok()
    } else {
        writeln!(stdout, "{}", text()).is_ok()
    };
    if !printed {
        return 5;
    }
    match value {
        MessageToolResult::Returned(_) => 0,
        MessageToolResult::Refused(_) => failure_exit,
    }
}

#[cfg(test)]
#[path = "message_commands_test.rs"]
mod tests;
