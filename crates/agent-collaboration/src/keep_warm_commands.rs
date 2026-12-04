#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Runs one D99 keep-warm tool on the Router's coordination socket.
use crate::endpoint_commands::resolve_directory;
use clap::Parser;
use collaboration_client::switchboard_coordination_ports::keep_warm_tools::{
    KeepWarmAnswer, KeepWarmToolRefusal, KeepWarmToolResult, keep_warm_answer_text,
};
use collaboration_client::{ClientError, CollaborationClient};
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
    let call = match args.operation.prepare() {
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
    let result = runtime.block_on(async {
        let client = CollaborationClient::connect(
            &directory,
            "agent-collaboration",
            env!("CARGO_PKG_VERSION"),
        )
        .await?;
        call.execute(&client).await
    });
    match result {
        Ok(result) => report(&result, args.json, 3),
        Err(_) => report_refusal(KeepWarmToolRefusal::TransportUnavailable {}, args.json, 3),
    }
}

impl KeepWarmCall {
    async fn execute(
        self,
        client: &CollaborationClient,
    ) -> Result<KeepWarmToolResult<KeepWarmAnswer>, ClientError> {
        match self {
            Self::Set(args) => client.keep_warm_set(args).await,
            Self::Clear(args) => client.keep_warm_clear(args).await,
            Self::List(args) => client.keep_warm_list(args).await,
            Self::Effective(args) => client.keep_warm_effective(args).await,
        }
    }
}

fn report_refusal(refusal: KeepWarmToolRefusal, json: bool, exit_code: i32) -> i32 {
    let result: KeepWarmToolResult<KeepWarmAnswer> = KeepWarmToolResult::Refused(refusal);
    report(&result, json, exit_code)
}

fn report(result: &KeepWarmToolResult<KeepWarmAnswer>, json: bool, failure_exit: i32) -> i32 {
    let mut stdout = std::io::stdout().lock();
    let printed = if json {
        serde_json::to_writer(&mut stdout, result).is_ok() && writeln!(stdout).is_ok()
    } else {
        writeln!(stdout, "{}", keep_warm_answer_text(result)).is_ok()
    };
    if !printed {
        return 5;
    }
    match result {
        KeepWarmToolResult::Returned(_) => 0,
        KeepWarmToolResult::Refused(_) => failure_exit,
    }
}
