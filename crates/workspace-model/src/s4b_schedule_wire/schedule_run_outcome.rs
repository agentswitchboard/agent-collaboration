#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::{RunFailureSummary, StartFailureReason};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// How one try went on the Mac.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScheduleRunOutcome {
    /// The session accepted the turn, at this time on the Mac's clock.
    TurnAccepted { accepted_at: crate::Timestamp },
    /// The turn could not start; Central retries at the next five-minute mark or records a miss.
    StartFailed { reason: StartFailureReason },
    /// The turn ended.
    TurnFinished {},
    /// The turn failed, with what the Router reported.
    TurnFailed { summary: RunFailureSummary },
}

impl ScheduleRunOutcome {
    /// Which report this is, as its acknowledgement echoes it.
    #[must_use]
    pub fn kind(&self) -> ScheduleRunReportKind {
        match self {
            Self::TurnAccepted { .. } => ScheduleRunReportKind::TurnAccepted,
            Self::StartFailed { .. } => ScheduleRunReportKind::StartFailed,
            Self::TurnFinished {} => ScheduleRunReportKind::TurnFinished,
            Self::TurnFailed { .. } => ScheduleRunReportKind::TurnFailed,
        }
    }
}

/// Which report an acknowledgement is for. One try is reported more than once (accepted, then
/// finished or failed), so the run and try alone do not say which report was acknowledged.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ScheduleRunReportKind {
    TurnAccepted,
    StartFailed,
    TurnFinished,
    TurnFailed,
}
