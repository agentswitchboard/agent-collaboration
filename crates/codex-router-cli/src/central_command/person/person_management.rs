//! Owner schedule and wake actions and a workspace manager's explicit work-log deletion.
use std::io::Write;

use central_person_link_client::{
    PersonLinkClient, PersonLinkError,
    approvals::WorkLogEntryId,
    automation::{AutomationId, DeliveryId, OperationId, SchedulePageLimit, WakePageLimit},
    machines::WorkspaceId,
    work_log::PersonDeleteWorkLogText,
};
use clap::{Args, Subcommand};

use super::{CentralCommandError, arguments::FleetTargetArguments};

#[path = "person_management_output.rs"]
mod output;
pub use output::ManagementExit;
use output::ManagementReply;

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct OutputArguments {
    #[command(flatten)]
    fleet: FleetTargetArguments,
    /// Print one JSON result document.
    #[arg(long)]
    json: bool,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct ScheduleChange {
    #[command(flatten)]
    output: OutputArguments,
    schedule_id: AutomationId,
    /// Reuse the same operation ID to reconcile a lost answer.
    #[arg(long, value_parser = parse_operation_id)]
    operation_id: Option<OperationId>,
}

#[derive(Subcommand, Clone, Debug, Eq, PartialEq)]
pub(crate) enum SchedulesCommand {
    Export {
        #[command(flatten)]
        output: OutputArguments,
        schedule_id: AutomationId,
        #[arg(long)]
        file: std::path::PathBuf,
    },
    Import {
        #[command(flatten)]
        output: OutputArguments,
        #[arg(long)]
        file: std::path::PathBuf,
        #[arg(long,value_parser=parse_target)]
        target: central_person_link_client::automation::SessionRef,
        #[arg(long,value_parser=parse_operation_id)]
        operation_id: Option<OperationId>,
    },
    /// List a page of schedules in schedule ID order.
    List {
        #[command(flatten)]
        output: OutputArguments,
        /// Continue after the previous page's nextAfterScheduleId.
        #[arg(long)]
        after: Option<AutomationId>,
        #[arg(long, value_parser = parse_schedule_limit)]
        limit: Option<SchedulePageLimit>,
    },
    /// Stop future runs while retaining the schedule.
    #[command(visible_alias = "pause")]
    Disable(ScheduleChange),
    /// Enable a disabled schedule.
    #[command(visible_alias = "resume")]
    Enable(ScheduleChange),
    UpdateTiming {
        #[command(flatten)]
        change: ScheduleChange,
        #[arg(long, value_parser=parse_timing)]
        timing: central_person_link_client::automation::TimingRule,
        #[arg(long, value_parser=parse_end)]
        ends_at: central_person_link_client::automation::ScheduleEnd,
    },
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct DeliveryChange {
    #[command(flatten)]
    output: OutputArguments,
    #[arg(value_parser = parse_delivery_id)]
    delivery_id: DeliveryId,
    /// Reuse the same operation ID to reconcile a lost answer.
    #[arg(long, value_parser = parse_operation_id)]
    operation_id: Option<OperationId>,
}

#[derive(Subcommand, Clone, Debug, Eq, PartialEq)]
pub(crate) enum WakesCommand {
    /// List a page of retired wake deliveries in delivery ID order.
    Retired {
        #[command(flatten)]
        output: OutputArguments,
        /// Continue after the previous page's nextAfterDeliveryId.
        #[arg(long, value_parser = parse_delivery_id)]
        after: Option<DeliveryId>,
        #[arg(long, value_parser = parse_wake_limit)]
        limit: Option<WakePageLimit>,
    },
    /// Schedule another attempt for a retired delivery.
    Retry(DeliveryChange),
    /// Discard a retired delivery.
    Discard(DeliveryChange),
}

#[derive(Subcommand, Clone, Debug, Eq, PartialEq)]
pub(crate) enum WorkLogCommand {
    /// Permanently erase an entry's text and preserve its history.
    DeleteText {
        #[command(flatten)]
        output: OutputArguments,
        workspace_id: WorkspaceId,
        entry_id: WorkLogEntryId,
        /// Confirm this text deletion cannot be undone.
        #[arg(long, required = true)]
        confirm_permanent_delete: bool,
    },
}

fn parse_operation_id(value: &str) -> Result<OperationId, String> {
    OperationId::try_from(value.to_owned()).map_err(|error| error.to_string())
}

fn parse_delivery_id(value: &str) -> Result<DeliveryId, String> {
    DeliveryId::try_from(value.to_owned()).map_err(|error| error.to_string())
}

fn parse_schedule_limit(value: &str) -> Result<SchedulePageLimit, String> {
    SchedulePageLimit::new(value.parse().map_err(|_| "invalid schedule page limit")?)
        .map_err(|error| error.to_string())
}

fn parse_wake_limit(value: &str) -> Result<WakePageLimit, String> {
    WakePageLimit::new(value.parse().map_err(|_| "invalid wake page limit")?)
        .map_err(|error| error.to_string())
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ManagementCommand {
    Schedules(SchedulesCommand),
    Wakes(WakesCommand),
    WorkLog(WorkLogCommand),
}

fn parse_target(input: &str) -> Result<central_person_link_client::automation::SessionRef, String> {
    serde_json::from_str(input).map_err(|_| "invalid schedule destination".to_owned())
}
fn parse_timing(input: &str) -> Result<central_person_link_client::automation::TimingRule, String> {
    serde_json::from_str(input).map_err(|_| "invalid timing JSON".to_owned())
}
fn parse_end(input: &str) -> Result<central_person_link_client::automation::ScheduleEnd, String> {
    serde_json::from_str(input).map_err(|_| "invalid schedule end JSON".to_owned())
}
impl ManagementCommand {
    fn output(&self) -> &OutputArguments {
        match self {
            Self::Schedules(
                SchedulesCommand::List { output, .. }
                | SchedulesCommand::Export { output, .. }
                | SchedulesCommand::Import { output, .. },
            )
            | Self::Wakes(WakesCommand::Retired { output, .. })
            | Self::WorkLog(WorkLogCommand::DeleteText { output, .. }) => output,
            Self::Schedules(
                SchedulesCommand::UpdateTiming { change: args, .. }
                | SchedulesCommand::Enable(args)
                | SchedulesCommand::Disable(args),
            ) => &args.output,
            Self::Wakes(WakesCommand::Retry(args) | WakesCommand::Discard(args)) => &args.output,
        }
    }

    pub(super) fn fleet(&self) -> &FleetTargetArguments {
        &self.output().fleet
    }

    async fn execute(self, client: &PersonLinkClient) -> Result<ManagementReply, PersonLinkError> {
        match self {
            Self::Schedules(command) => match command {
                SchedulesCommand::Export { schedule_id, .. } => {
                    client.export_schedule(schedule_id).await
                }
                SchedulesCommand::Import {
                    target,
                    file,
                    operation_id,
                    ..
                } => {
                    let jsonl = tokio::fs::read_to_string(file)
                        .await
                        .map_err(|_| PersonLinkError::Protocol)?;
                    client.import_schedule(target, jsonl, operation_id).await
                }
                SchedulesCommand::List { after, limit, .. } => {
                    client
                        .list_schedules(after, limit.unwrap_or_default())
                        .await
                }
                SchedulesCommand::UpdateTiming {
                    change,
                    timing,
                    ends_at,
                } => {
                    client
                        .update_schedule_timing(
                            change.schedule_id,
                            change.operation_id,
                            timing,
                            ends_at,
                        )
                        .await
                }
                SchedulesCommand::Enable(args) => {
                    client
                        .enable_schedule(args.schedule_id, args.operation_id)
                        .await
                }
                SchedulesCommand::Disable(args) => {
                    client
                        .disable_schedule(args.schedule_id, args.operation_id)
                        .await
                }
            }
            .map(ManagementReply::Schedule),
            Self::Wakes(WakesCommand::Retired { after, limit, .. }) => client
                .list_retired_wakes(after, limit.unwrap_or_default())
                .await
                .map(ManagementReply::Retired),
            Self::Wakes(WakesCommand::Retry(args)) => client
                .retry_wake_delivery(args.delivery_id, args.operation_id)
                .await
                .map(ManagementReply::Delivery),
            Self::Wakes(WakesCommand::Discard(args)) => client
                .discard_wake_delivery(args.delivery_id, args.operation_id)
                .await
                .map(ManagementReply::Delivery),
            Self::WorkLog(WorkLogCommand::DeleteText {
                workspace_id,
                entry_id,
                confirm_permanent_delete,
                ..
            }) => client
                .delete_work_log_text(PersonDeleteWorkLogText {
                    workspace_id,
                    entry_id,
                    confirm_permanent_delete,
                })
                .await
                .map(ManagementReply::Deletion),
        }
    }
}

pub(super) async fn run(
    command: ManagementCommand,
    client: &PersonLinkClient,
    stdout: &mut impl Write,
) -> Result<ManagementExit, CentralCommandError> {
    let json = command.output().json;
    let export =
        if let ManagementCommand::Schedules(SchedulesCommand::Export { file, .. }) = &command {
            Some(file.clone())
        } else {
            None
        };
    let answer = command.execute(client).await;
    if let (
        Some(path),
        Ok(ManagementReply::Schedule(
            central_person_link_client::automation::ScheduleResult::Answered(
                central_person_link_client::automation::ScheduleAnswer::Exported { jsonl, .. },
            ),
        )),
    ) = (export, &answer)
    {
        use tokio::io::AsyncWriteExt;
        let mut out = tokio::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)
            .await?;
        out.write_all(jsonl.as_bytes()).await?;
        out.flush().await?;
    }
    output::write_answer(answer, json, stdout)
}

#[cfg(test)]
#[path = "person_management_test.rs"]
mod tests;
