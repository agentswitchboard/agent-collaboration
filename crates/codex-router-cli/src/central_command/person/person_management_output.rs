//! Preserve Central's typed answers in JSON, with distinct exits for refusals and lost replies.
use std::io::Write;

use central_person_link_client::{
    PersonLinkError,
    approvals::LinkCallRefusal,
    automation::{
        PersonRetiredWakesPage, ScheduleAnswer, ScheduleChangeExtent, ScheduleResult,
        ScheduleSummaryView, WakeAnswer, WakeChangeExtent, WakeResult,
    },
    work_log::PersonDeleteWorkLogTextReply as Deletion,
};
use serde::Serialize;
use serde_json::json;

use super::CentralCommandError;

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ManagementExit {
    #[error("Central completed the operation")]
    Success,
    #[error("Central refused the operation")]
    Refused,
    #[error("Central could not confirm the complete operation")]
    Unknown,
}

impl ManagementExit {
    pub const fn code(self) -> i32 {
        match self {
            Self::Success => 0,
            Self::Refused => 3,
            Self::Unknown => 8,
        }
    }
}

#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum ManagementReply {
    Schedule(ScheduleResult),
    Retired(PersonRetiredWakesPage),
    Delivery(WakeResult),
    Deletion(Deletion),
}

impl ManagementReply {
    fn status(&self) -> ManagementExit {
        match self {
            Self::Schedule(ScheduleResult::Failed(error)) => match error.what_changed {
                ScheduleChangeExtent::Unknown | ScheduleChangeExtent::SomeApplied => {
                    ManagementExit::Unknown
                }
                ScheduleChangeExtent::Nothing => ManagementExit::Refused,
            },
            Self::Delivery(WakeResult::Failed(error)) => match error.what_changed {
                WakeChangeExtent::Unknown | WakeChangeExtent::SomeApplied => {
                    ManagementExit::Unknown
                }
                WakeChangeExtent::Nothing => ManagementExit::Refused,
            },
            Self::Deletion(Deletion::InvalidInput {} | Deletion::NotFound {}) => {
                ManagementExit::Refused
            }
            Self::Schedule(ScheduleResult::Answered(_))
            | Self::Retired(_)
            | Self::Delivery(WakeResult::Answered(_))
            | Self::Deletion(Deletion::Deleted { .. }) => ManagementExit::Success,
        }
    }

    fn write_text(&self, stdout: &mut impl Write) -> Result<(), CentralCommandError> {
        match self {
            Self::Deletion(Deletion::Deleted { entry_id }) => {
                writeln!(stdout, "Permanently deleted the text of entry {entry_id}.")?
            }
            Self::Deletion(Deletion::NotFound {}) => writeln!(stdout, "Work-log entry not found.")?,
            Self::Deletion(Deletion::InvalidInput {}) => {
                writeln!(stdout, "Confirm deletion with --confirm-permanent-delete.")?
            }
            Self::Retired(page) => {
                if page.deliveries.is_empty() {
                    writeln!(stdout, "No readable retired deliveries on this page.")?;
                }
                for row in &page.deliveries {
                    write!(
                        stdout,
                        "{}  wake {}  through {}",
                        row.delivery_id.as_str(),
                        row.wake_id,
                        row.covered_through_at.to_rfc3339()
                    )?;
                    if let Some(reason) = row.failure_reason {
                        write!(stdout, "  {reason:?}")?;
                    }
                    writeln!(stdout)?;
                }
                if page.unreadable_records != 0 {
                    writeln!(
                        stdout,
                        "{} delivery records could not be read.",
                        page.unreadable_records
                    )?;
                }
                if let Some(cursor) = &page.next_after_delivery_id {
                    writeln!(
                        stdout,
                        "Next page: codex-router central wakes retired --after {}",
                        cursor.as_str()
                    )?;
                }
            }
            Self::Schedule(ScheduleResult::Answered(ScheduleAnswer::Listed {
                schedules,
                next_after_schedule_id,
                ..
            })) => {
                if schedules.is_empty() {
                    writeln!(stdout, "No schedules on this page.")?;
                }
                for row in schedules {
                    write_schedule(row, stdout)?;
                }
                if let Some(cursor) = next_after_schedule_id {
                    writeln!(
                        stdout,
                        "Next page: codex-router central schedules list --after {cursor}"
                    )?;
                }
            }
            Self::Schedule(ScheduleResult::Answered(
                ScheduleAnswer::Disabled {
                    operation_id,
                    schedule,
                }
                | ScheduleAnswer::TimingUpdated {
                    operation_id,
                    schedule,
                }
                | ScheduleAnswer::Enabled {
                    operation_id,
                    schedule,
                },
            )) => {
                write_schedule(schedule, stdout)?;
                writeln!(stdout, "Operation ID: {}", operation_id.as_str())?;
            }
            Self::Schedule(ScheduleResult::Answered(ScheduleAnswer::Exported {
                schedule_id,
                ..
            })) => writeln!(stdout, "Exported schedule {schedule_id}.")?,
            Self::Schedule(ScheduleResult::Answered(ScheduleAnswer::Imported {
                schedule_ids,
                ..
            })) => {
                for id in schedule_ids {
                    writeln!(stdout, "Imported disabled schedule {id}.")?;
                }
            }
            Self::Schedule(ScheduleResult::Failed(error)) => {
                writeln!(
                    stdout,
                    "Schedule operation failed ({:?}). Next action: {:?}.",
                    error.code, error.next_action
                )?;
                if let Some(id) = &error.operation_id {
                    writeln!(stdout, "Operation ID: {}", id.as_str())?;
                }
            }
            Self::Delivery(WakeResult::Answered(WakeAnswer::DeliveryRetryScheduled {
                operation_id,
                delivery_id,
            })) => {
                writeln!(
                    stdout,
                    "Scheduled a retry for delivery {}. Delivery is unconfirmed. Operation ID: {}",
                    delivery_id.as_str(),
                    operation_id.as_str()
                )?;
            }
            Self::Delivery(WakeResult::Answered(WakeAnswer::RetiredDeliveryDiscarded {
                operation_id,
                delivery_id,
            })) => {
                writeln!(
                    stdout,
                    "Discarded retired delivery {}. Operation ID: {}",
                    delivery_id.as_str(),
                    operation_id.as_str()
                )?;
            }
            Self::Delivery(WakeResult::Failed(error)) => {
                writeln!(
                    stdout,
                    "Wake delivery operation failed ({:?}). Next action: {:?}.",
                    error.code, error.next_action
                )?;
                if let Some(id) = &error.operation_id {
                    writeln!(stdout, "Operation ID: {}", id.as_str())?;
                }
            }
            Self::Schedule(ScheduleResult::Answered(_))
            | Self::Delivery(WakeResult::Answered(_)) => {
                return Err(PersonLinkError::Protocol.into());
            }
        }
        Ok(())
    }
}

fn write_schedule(row: &ScheduleSummaryView, stdout: &mut impl Write) -> std::io::Result<()> {
    write!(
        stdout,
        "{}  {:?}  {}/{}",
        row.schedule_id(),
        row.state(),
        row.target().machine_id,
        row.target().session_id
    )?;
    if let Some(next) = row.next_due_at() {
        write!(stdout, "  next {}", next.to_rfc3339())?;
    }
    writeln!(stdout)
}

pub(super) fn write_answer(
    answer: Result<ManagementReply, PersonLinkError>,
    json: bool,
    stdout: &mut impl Write,
) -> Result<ManagementExit, CentralCommandError> {
    let status = match answer {
        Ok(reply) => {
            if json {
                serde_json::to_writer(&mut *stdout, &reply)?;
                writeln!(stdout)?;
            } else {
                reply.write_text(stdout)?;
            }
            reply.status()
        }
        Err(PersonLinkError::CallRefused(reason)) => {
            if json {
                writeln!(stdout, "{}", json!({"result":"refused","reason":reason}))?;
            } else if reason == LinkCallRefusal::NotPermitted {
                writeln!(
                    stdout,
                    "This person does not have permission for this action."
                )?;
            } else {
                writeln!(stdout, "Central refused this operation ({reason:?}).")?;
            }
            ManagementExit::Refused
        }
        Err(PersonLinkError::AutomationAnswerLost { operation_id }) => {
            if json {
                writeln!(
                    stdout,
                    "{}",
                    json!({"error":"answerLost","operationId":operation_id})
                )?;
            } else {
                writeln!(
                    stdout,
                    "Outcome unknown. Repeat the same command with --operation-id {}.",
                    operation_id.as_str()
                )?;
            }
            ManagementExit::Unknown
        }
        Err(PersonLinkError::WorkLogDeletionAnswerLost {
            workspace_id,
            entry_id,
        }) => {
            if json {
                writeln!(
                    stdout,
                    "{}",
                    json!({"error":"answerLost","workspaceId":workspace_id,"entryId":entry_id})
                )?;
            } else {
                writeln!(
                    stdout,
                    "Deletion outcome unknown. Check entry {entry_id} in workspace {workspace_id}."
                )?;
            }
            ManagementExit::Unknown
        }
        Err(error) => return Err(error.into()),
    };
    stdout.flush()?;
    Ok(status)
}
