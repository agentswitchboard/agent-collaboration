#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Parses schedule CLI arguments into the coordination tool inputs.

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_coordination_ports::schedule_tools::{
    ScheduleChangeArguments, ScheduleCreateArguments, ScheduleCreateInstructionArguments,
    ScheduleExportArguments, ScheduleImportArguments, ScheduleListArguments,
    ScheduleListInstructionRevisionsArguments, ScheduleListInstructionsArguments,
    ScheduleRunShowArguments, ScheduleRunsListArguments, ScheduleShowArguments,
    ScheduleShowInstructionArguments, ScheduleToolRefusal, ScheduleUpdateInstructionArguments,
    ScheduleUpdateInstructionTemplateArguments, ScheduleUpdateTimeoutArguments,
    ScheduleUpdateTimingArguments, SessionId,
};
use serde::de::DeserializeOwned;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "agent-collaboration schedule",
    bin_name = "agent-collaboration schedule",
    arg_required_else_help = true
)]
pub(super) struct ScheduleArguments {
    #[command(subcommand)]
    pub(super) operation: ScheduleCommand,
    #[arg(long, global = true)]
    pub(super) json: bool,
    #[arg(long, global = true)]
    pub(super) service_directory: Option<PathBuf>,
}

#[derive(Subcommand)]
pub(super) enum ScheduleCommand {
    CreateInstruction {
        #[arg(long)]
        operation_id: Option<String>,
        #[arg(long)]
        name: String,
        #[arg(long)]
        body: String,
    },
    UpdateInstructionTemplate {
        #[arg(long)]
        operation_id: Option<String>,
        #[arg(long)]
        instruction_id: String,
        #[arg(long)]
        body: String,
    },
    ShowInstruction {
        #[arg(long)]
        instruction_id: String,
        #[arg(long)]
        revision: Option<u32>,
    },
    ListInstructions {
        #[arg(long)]
        after_instruction_id: Option<String>,
        #[arg(long)]
        limit: Option<u16>,
    },
    ListInstructionRevisions {
        #[arg(long)]
        instruction_id: String,
        #[arg(long)]
        after_revision: Option<u32>,
        #[arg(long)]
        limit: Option<u16>,
    },
    Export {
        #[arg(long)]
        schedule_id: String,
        #[arg(long)]
        file: PathBuf,
    },
    Import {
        #[arg(long)]
        operation_id: Option<String>,
        #[arg(long)]
        target: String,
        #[arg(long)]
        file: PathBuf,
    },
    Create(CreateArgs),
    List(ListArgs),
    Show(ScheduleKey),
    UpdateInstruction(InstructionArgs),
    UpdateTiming(TimingArgs),
    UpdateTimeout(TimeoutArgs),
    Disable(ChangeArgs),
    Enable(ChangeArgs),
    #[command(subcommand)]
    Runs(RunsCommand),
}

#[derive(Subcommand)]
pub(super) enum RunsCommand {
    List(RunsListArgs),
    Show {
        #[arg(long)]
        run_id: String,
    },
}

#[derive(Args)]
pub(super) struct CreateArgs {
    #[arg(long, value_name = "PAIR_JSON")]
    target: String,
    #[arg(long)]
    thread_ownership: String,
    #[arg(long)]
    catch_up_on_reconnect: bool,
    #[arg(long)]
    run_session_mode: Option<String>,
    #[arg(long, value_name = "JSON")]
    fresh_launch: Option<String>,
    #[arg(long, value_name = "JSON")]
    timing: String,
    #[arg(long, value_name = "JSON")]
    ends_at: String,
    #[arg(long, allow_hyphen_values = true)]
    instruction: String,
    #[arg(long)]
    instruction_template_id: Option<String>,
    #[arg(long)]
    instruction_revision: Option<u32>,
    #[arg(long)]
    run_timeout_seconds: Option<u32>,
    #[arg(long)]
    operation_id: Option<String>,
}

#[derive(Args)]
pub(super) struct ListArgs {
    #[arg(long)]
    state: Option<String>,
    #[arg(long, value_name = "PAIR_JSON")]
    target: Option<String>,
    #[arg(long, value_name = "JSON")]
    creator: Option<String>,
    #[arg(long)]
    limit: Option<u16>,
    #[arg(long)]
    after_schedule_id: Option<String>,
}

#[derive(Args)]
pub(super) struct ScheduleKey {
    #[arg(long)]
    schedule_id: String,
}

#[derive(Args)]
pub(super) struct ChangeArgs {
    #[command(flatten)]
    schedule: ScheduleKey,
    #[arg(long)]
    operation_id: Option<String>,
}

#[derive(Args)]
pub(super) struct InstructionArgs {
    #[command(flatten)]
    change: ChangeArgs,
    #[arg(long, allow_hyphen_values = true)]
    instruction: String,
    #[arg(long)]
    instruction_template_id: Option<String>,
    #[arg(long)]
    instruction_revision: Option<u32>,
}

#[derive(Args)]
pub(super) struct TimingArgs {
    #[command(flatten)]
    change: ChangeArgs,
    #[arg(long)]
    timing: String,
    #[arg(long)]
    ends_at: String,
}
#[derive(Args)]
pub(super) struct TimeoutArgs {
    #[command(flatten)]
    change: ChangeArgs,
    #[arg(long)]
    run_timeout_seconds: u32,
}

#[derive(Args)]
pub(super) struct RunsListArgs {
    #[arg(long)]
    schedule_id: Option<String>,
    #[arg(long)]
    state: Option<String>,
    #[arg(long)]
    limit: Option<u16>,
    #[arg(long)]
    after_run_id: Option<String>,
}

pub(super) enum ScheduleCall {
    CreateInstruction(ScheduleCreateInstructionArguments),
    UpdateInstructionTemplate(ScheduleUpdateInstructionTemplateArguments),
    ShowInstruction(ScheduleShowInstructionArguments),
    ListInstructions(ScheduleListInstructionsArguments),
    ListInstructionRevisions(ScheduleListInstructionRevisionsArguments),
    Export(ScheduleExportArguments),
    Import(ScheduleImportArguments),
    Create(ScheduleCreateArguments),
    List(ScheduleListArguments),
    Show(ScheduleShowArguments),
    UpdateInstruction(ScheduleUpdateInstructionArguments),
    UpdateTiming(ScheduleUpdateTimingArguments),
    UpdateTimeout(ScheduleUpdateTimeoutArguments),
    Disable(ScheduleChangeArguments),
    Enable(ScheduleChangeArguments),
    RunsList(ScheduleRunsListArguments),
    RunShow(ScheduleRunShowArguments),
}

impl ScheduleCommand {
    pub(super) fn prepare(
        self,
        caller_session_id: Option<SessionId>,
    ) -> Result<ScheduleCall, ScheduleToolRefusal> {
        Ok(match self {
            Self::CreateInstruction {
                operation_id,
                name,
                body,
                ..
            } => ScheduleCall::CreateInstruction(ScheduleCreateInstructionArguments {
                caller_session_id,
                operation_id: optional_word(operation_id)?,
                name: word(name)?,
                body: word(body)?,
            }),
            Self::UpdateInstructionTemplate {
                operation_id,
                instruction_id,
                body,
                ..
            } => ScheduleCall::UpdateInstructionTemplate(
                ScheduleUpdateInstructionTemplateArguments {
                    caller_session_id,
                    operation_id: optional_word(operation_id)?,
                    instruction_id: word(instruction_id)?,
                    body: word(body)?,
                },
            ),
            Self::ShowInstruction {
                instruction_id,
                revision,
                ..
            } => ScheduleCall::ShowInstruction(ScheduleShowInstructionArguments {
                caller_session_id,
                instruction_id: word(instruction_id)?,
                revision,
            }),
            Self::ListInstructions {
                after_instruction_id,
                limit,
                ..
            } => ScheduleCall::ListInstructions(ScheduleListInstructionsArguments {
                caller_session_id,
                after_instruction_id: optional_word(after_instruction_id)?,
                limit: limit.map(number).transpose()?.unwrap_or_default(),
            }),
            Self::ListInstructionRevisions {
                instruction_id,
                after_revision,
                limit,
                ..
            } => {
                ScheduleCall::ListInstructionRevisions(ScheduleListInstructionRevisionsArguments {
                    caller_session_id,
                    instruction_id: word(instruction_id)?,
                    after_revision,
                    limit: limit.map(number).transpose()?.unwrap_or_default(),
                })
            }
            Self::Export { schedule_id, .. } => ScheduleCall::Export(ScheduleExportArguments {
                caller_session_id,
                schedule_id: word(schedule_id)?,
            }),
            Self::Import {
                operation_id,
                target,
                file,
                ..
            } => ScheduleCall::Import(ScheduleImportArguments {
                caller_session_id,
                operation_id: optional_word(operation_id)?,
                target: parse_json(&target)?,
                jsonl: std::fs::read_to_string(file)
                    .map_err(|_| ScheduleToolRefusal::InvalidArguments)?,
            }),
            Self::Create(args) => ScheduleCall::Create(ScheduleCreateArguments {
                catch_up_on_reconnect: args.catch_up_on_reconnect,
                run_session_mode: optional_word(args.run_session_mode)?,
                fresh_launch: args.fresh_launch.as_deref().map(parse_json).transpose()?,
                caller_session_id,
                target: parse_json(&args.target)?,
                thread_ownership: word(args.thread_ownership)?,
                timing: parse_json(&args.timing)?,
                ends_at: parse_json(&args.ends_at)?,
                instruction: word(args.instruction)?,
                instruction_template_id: optional_word(args.instruction_template_id)?,
                instruction_revision: args.instruction_revision,
                run_timeout_seconds: args.run_timeout_seconds.map(number).transpose()?,
                operation_id: optional_word(args.operation_id)?,
            }),
            Self::List(args) => ScheduleCall::List(ScheduleListArguments {
                caller_session_id,
                state: optional_word(args.state)?,
                target: args.target.as_deref().map(parse_json).transpose()?,
                creator: args.creator.as_deref().map(parse_json).transpose()?,
                limit: args.limit.map(number).transpose()?.unwrap_or_default(),
                after_schedule_id: optional_word(args.after_schedule_id)?,
            }),
            Self::Show(args) => ScheduleCall::Show(ScheduleShowArguments {
                caller_session_id,
                schedule_id: word(args.schedule_id)?,
            }),
            Self::UpdateInstruction(args) => {
                ScheduleCall::UpdateInstruction(ScheduleUpdateInstructionArguments {
                    caller_session_id,
                    schedule_id: word(args.change.schedule.schedule_id)?,
                    operation_id: optional_word(args.change.operation_id)?,
                    instruction: word(args.instruction)?,
                    instruction_template_id: optional_word(args.instruction_template_id)?,
                    instruction_revision: args.instruction_revision,
                })
            }
            Self::UpdateTiming(args) => ScheduleCall::UpdateTiming(ScheduleUpdateTimingArguments {
                caller_session_id,
                schedule_id: word(args.change.schedule.schedule_id)?,
                operation_id: optional_word(args.change.operation_id)?,
                timing: parse_json(&args.timing)?,
                ends_at: parse_json(&args.ends_at)?,
            }),
            Self::UpdateTimeout(args) => {
                ScheduleCall::UpdateTimeout(ScheduleUpdateTimeoutArguments {
                    caller_session_id,
                    schedule_id: word(args.change.schedule.schedule_id)?,
                    operation_id: optional_word(args.change.operation_id)?,
                    run_timeout_seconds: number(args.run_timeout_seconds)?,
                })
            }
            Self::Disable(args) => ScheduleCall::Disable(args.prepare(caller_session_id)?),
            Self::Enable(args) => ScheduleCall::Enable(args.prepare(caller_session_id)?),
            Self::Runs(RunsCommand::List(args)) => {
                ScheduleCall::RunsList(ScheduleRunsListArguments {
                    caller_session_id,
                    schedule_id: optional_word(args.schedule_id)?,
                    state: optional_word(args.state)?,
                    limit: args.limit.map(number).transpose()?.unwrap_or_default(),
                    after_run_id: optional_word(args.after_run_id)?,
                })
            }
            Self::Runs(RunsCommand::Show { run_id }) => {
                ScheduleCall::RunShow(ScheduleRunShowArguments {
                    caller_session_id,
                    run_id: word(run_id)?,
                })
            }
        })
    }
}

impl ChangeArgs {
    fn prepare(
        self,
        caller_session_id: Option<SessionId>,
    ) -> Result<ScheduleChangeArguments, ScheduleToolRefusal> {
        Ok(ScheduleChangeArguments {
            caller_session_id,
            schedule_id: word(self.schedule.schedule_id)?,
            operation_id: optional_word(self.operation_id)?,
        })
    }
}

fn parse_json<T: DeserializeOwned>(text: &str) -> Result<T, ScheduleToolRefusal> {
    serde_json::from_str(text).map_err(|_| ScheduleToolRefusal::InvalidArguments)
}

fn word<T: DeserializeOwned>(text: String) -> Result<T, ScheduleToolRefusal> {
    serde_json::from_value(serde_json::Value::String(text))
        .map_err(|_| ScheduleToolRefusal::InvalidArguments)
}

fn optional_word<T: DeserializeOwned>(
    text: Option<String>,
) -> Result<Option<T>, ScheduleToolRefusal> {
    text.map(word).transpose()
}

fn number<Input, Value: TryFrom<Input>>(number: Input) -> Result<Value, ScheduleToolRefusal> {
    Value::try_from(number).map_err(|_| ScheduleToolRefusal::InvalidArguments)
}
