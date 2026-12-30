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
    TurnAccepted {
        accepted_at: crate::Timestamp,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_session_id: Option<workspace_ids::SessionId>,
    },
    /// The turn could not start; Central retries at the next five-minute mark or records a miss.
    StartFailed { reason: StartFailureReason },
    /// The turn ended.
    TurnFinished {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_session_id: Option<workspace_ids::SessionId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_summary: Option<RunSummaryText>,
    },
    /// The turn failed, with what the Router reported.
    TurnFailed {
        summary: RunFailureSummary,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_session_id: Option<workspace_ids::SessionId>,
    },
}

impl ScheduleRunOutcome {
    pub fn finished() -> Self {
        Self::TurnFinished {
            run_session_id: None,
            run_summary: None,
        }
    }
    pub fn failed(summary: RunFailureSummary) -> Self {
        Self::TurnFailed {
            summary,
            run_session_id: None,
        }
    }
    /// Which report this is, as its acknowledgement echoes it.
    #[must_use]
    pub fn kind(&self) -> ScheduleRunReportKind {
        match self {
            Self::TurnAccepted { .. } => ScheduleRunReportKind::TurnAccepted,
            Self::StartFailed { .. } => ScheduleRunReportKind::StartFailed,
            Self::TurnFinished { .. } => ScheduleRunReportKind::TurnFinished,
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

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct RunSummaryText(#[serde(deserialize_with = "decode_summary")] String);
impl RunSummaryText {
    pub fn from_turn(text: &str) -> Self {
        let mut summary = String::new();
        for ch in text
            .chars()
            .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
        {
            if summary.len() + ch.len_utf8() > 4096 {
                break;
            }
            summary.push(ch);
        }
        Self(summary)
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl TryFrom<String> for RunSummaryText {
    type Error = &'static str;
    fn try_from(raw: String) -> Result<Self, Self::Error> {
        if raw.len() > 4096
            || raw
                .chars()
                .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
        {
            return Err("invalid run summary");
        }
        Ok(Self(raw))
    }
}
fn decode_summary<'de, D: serde::Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    let text =
        RunSummaryText::try_from(String::deserialize(input)?).map_err(serde::de::Error::custom)?;
    Ok(text.0)
}

#[cfg(test)]
#[path = "schedule_run_outcome_test.rs"]
mod tests;
