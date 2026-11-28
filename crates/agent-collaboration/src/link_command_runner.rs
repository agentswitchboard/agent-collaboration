//! The one way a command-line command reaches a Central-backed tool.
//!
//! Each command sends the same arguments as its MCP tool over the collaboration API socket and
//! prints the same typed output: its text, or (with `--json`) the whole output. It exits 0 for
//! the answers the MCP server reports as a success and 3 for every other answer.
use std::{future::Future, io::Write, path::PathBuf};

use clap::Args;
use collaboration_client::{
    ClientError, CollaborationClient,
    protocol::{link_tool_result::LinkToolOutput, workspace_tools::SessionId},
};

use crate::{
    current_session_identity::read_harness_session_identity,
    endpoint_commands::{report_failure, resolve_directory},
};

const REFUSED_EXIT: i32 = 3;
const USAGE_EXIT: i32 = 2;

/// The options every Central-backed command group takes.
#[derive(Args)]
pub(crate) struct LinkCommandOptions {
    #[arg(long, global = true)]
    pub(crate) json: bool,
    #[arg(long, global = true)]
    service_directory: Option<PathBuf>,
}

impl LinkCommandOptions {
    /// Refuses an input this command no longer accepts, by name, before anything is sent.
    pub(crate) fn refuse_removed_input(&self, message: &str) -> i32 {
        report_failure("removedInput", message, USAGE_EXIT, self.json)
    }
}

/// Calls one tool for the harness session running this command and prints its answer.
pub(crate) fn run_link_call<Input, Call, Answer>(
    options: LinkCommandOptions,
    input_for_caller: impl FnOnce(SessionId) -> Input,
    call: Call,
) -> i32
where
    Call: FnOnce(CollaborationClient, Input) -> Answer,
    Answer: Future<Output = Result<LinkToolOutput, ClientError>>,
{
    let caller = match read_harness_session_identity()
        .map_err(|error| error.to_string())
        .and_then(|identity| {
            identity
                .session_id
                .parse::<SessionId>()
                .map_err(|error| error.to_string())
        }) {
        Ok(caller) => caller,
        Err(message) => {
            return report_failure("identityUnavailable", &message, USAGE_EXIT, options.json);
        }
    };
    let directory = match resolve_directory(options.service_directory) {
        Ok(directory) => directory,
        Err(message) => return report_failure("invalidUsage", &message, USAGE_EXIT, options.json),
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return report_failure(
            "unavailable",
            "Client runtime unavailable",
            REFUSED_EXIT,
            options.json,
        );
    };
    let input = input_for_caller(caller);
    let answer = runtime.block_on(async {
        let client = CollaborationClient::connect(
            &directory,
            "agent-collaboration",
            env!("CARGO_PKG_VERSION"),
        )
        .await?;
        call(client, input).await
    });
    match answer {
        Ok(output) => print_output(&output, options.json),
        Err(error) => report_failure(
            "unavailable",
            &error.to_string(),
            REFUSED_EXIT,
            options.json,
        ),
    }
}

fn print_output(output: &LinkToolOutput, json: bool) -> i32 {
    let mut stdout = std::io::stdout().lock();
    let printed = if json {
        serde_json::to_writer(&mut stdout, output).is_ok() && writeln!(stdout).is_ok()
    } else {
        writeln!(stdout, "{}", output.text).is_ok()
    };
    if !printed {
        return 5;
    }
    if output.result.succeeded() {
        0
    } else {
        REFUSED_EXIT
    }
}
