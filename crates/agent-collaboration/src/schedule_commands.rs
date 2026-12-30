#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Runs one schedule tool on the Router's coordination socket.
use crate::{
    current_session_identity::{CurrentSessionIdentityError, read_caller_session_identity},
    endpoint_commands::resolve_directory,
};
use clap::Parser;
use collaboration_client::switchboard_coordination_ports::schedule_tools::{
    ScheduleAnswer, ScheduleToolRefusal, ScheduleToolResult, SessionId, schedule_answer_text,
};
use collaboration_client::{
    ClientError, CollaborationClient, central_tool_port::MessageCallerRefusal,
};
use std::{ffi::OsString, io::Write};

#[path = "schedule_command_arguments.rs"]
mod schedule_command_arguments;
use schedule_command_arguments::{ScheduleArguments, ScheduleCall};

pub fn is_schedule_command(arguments: &[OsString]) -> bool {
    arguments.first().is_some_and(|group| group == "schedule")
}

pub fn run_schedule_command(arguments: Vec<OsString>) -> i32 {
    let json = arguments
        .iter()
        .take_while(|argument| *argument != "--")
        .any(|argument| argument == "--json");
    let args = match ScheduleArguments::try_parse_from(arguments) {
        Ok(args) => args,
        Err(error) if !error.use_stderr() => {
            let _ = error.print();
            return 0;
        }
        Err(_) => return report_refusal(ScheduleToolRefusal::InvalidArguments, json, 2),
    };
    let export =
        if let schedule_command_arguments::ScheduleCommand::Export { file, .. } = &args.operation {
            Some(file.clone())
        } else {
            None
        };
    let call = match caller().and_then(|caller| args.operation.prepare(Some(caller))) {
        Ok(call) => call,
        Err(refusal) => return report_refusal(refusal, args.json, 2),
    };
    let Ok(directory) = resolve_directory(args.service_directory) else {
        return report_refusal(ScheduleToolRefusal::InvalidArguments, args.json, 2);
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return report_refusal(ScheduleToolRefusal::TransportUnavailable, args.json, 3);
    };
    let result = runtime.block_on(async {
        let client = crate::caller_token::connect_as_caller(&directory).await?;
        call.execute(&client).await
    });
    match result {
        Ok(ScheduleToolResult::Returned(ScheduleAnswer::Exported { jsonl, .. }))
            if export.is_some() =>
        {
            let Some(file) = export else { return 5 };
            if std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(file)
                .and_then(|mut out| out.write_all(jsonl.as_bytes()))
                .is_err()
            {
                return 5;
            }
            if args.json {
                println!("{{\"exported\":true}}");
            }
            0
        }
        Ok(result) => report(&result, args.json, 3),
        Err(_) => report_refusal(ScheduleToolRefusal::TransportUnavailable, args.json, 3),
    }
}

fn caller() -> Result<SessionId, ScheduleToolRefusal> {
    let identity = read_caller_session_identity().map_err(|error| match error {
        CurrentSessionIdentityError::Missing => {
            ScheduleToolRefusal::Caller(MessageCallerRefusal::CallerRequired)
        }
        CurrentSessionIdentityError::Ambiguous { .. }
        | CurrentSessionIdentityError::NotUnicode { .. }
        | CurrentSessionIdentityError::OverrideWithoutEndpoint => {
            ScheduleToolRefusal::InvalidCaller
        }
    })?;
    identity
        .session_id
        .parse()
        .map_err(|_| ScheduleToolRefusal::InvalidCaller)
}

impl ScheduleCall {
    async fn execute(
        self,
        client: &CollaborationClient,
    ) -> Result<ScheduleToolResult<ScheduleAnswer>, ClientError> {
        match self {
            Self::CreateInstruction(args) => client.schedule_create_instruction(args).await,
            Self::UpdateInstructionTemplate(args) => {
                client.schedule_update_instruction_template(args).await
            }
            Self::ShowInstruction(args) => client.schedule_show_instruction(args).await,
            Self::ListInstructions(args) => client.schedule_list_instructions(args).await,
            Self::ListInstructionRevisions(args) => {
                client.schedule_list_instruction_revisions(args).await
            }
            Self::Export(args) => client.schedule_export(args).await,
            Self::Import(args) => client.schedule_import(args).await,
            Self::Create(args) => client.schedule_create(args).await,
            Self::List(args) => client.schedule_list(args).await,
            Self::Show(args) => client.schedule_show(args).await,
            Self::UpdateInstruction(args) => client.schedule_update_instruction(args).await,
            Self::UpdateTiming(args) => client.schedule_update_timing(args).await,
            Self::UpdateTimeout(args) => client.schedule_update_timeout(args).await,
            Self::Disable(args) => client.schedule_disable(args).await,
            Self::Enable(args) => client.schedule_enable(args).await,
            Self::RunsList(args) => client.schedule_runs_list(args).await,
            Self::RunShow(args) => client.schedule_run_show(args).await,
        }
    }
}

fn report_refusal(refusal: ScheduleToolRefusal, json: bool, exit: i32) -> i32 {
    let result = ScheduleToolResult::<ScheduleAnswer>::Refused(refusal);
    report(&result, json, exit)
}

fn report(result: &ScheduleToolResult<ScheduleAnswer>, json: bool, failure_exit: i32) -> i32 {
    let mut stdout = std::io::stdout().lock();
    let printed = if json {
        serde_json::to_writer(&mut stdout, result).is_ok() && writeln!(stdout).is_ok()
    } else {
        writeln!(stdout, "{}", schedule_answer_text(result)).is_ok()
    };
    if !printed {
        return 5;
    }
    match result {
        ScheduleToolResult::Returned(_) => 0,
        ScheduleToolResult::Refused(_) => failure_exit,
    }
}

#[cfg(test)]
#[path = "schedule_commands_test.rs"]
mod tests;
