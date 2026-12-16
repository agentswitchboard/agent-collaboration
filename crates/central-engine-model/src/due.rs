use crate::{EngineTime, supported_time};
use central_storage::{CorruptReason, SafeInteger};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DueRow {
    pub key: crate::InstanceKey,
    pub occurrence_ms: i64,
    pub effective_due_ms: i64,
}

/// One row of a timed due list as the store read it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DueEntry {
    /// The row names its subject and both of its times are readable.
    Due(DueRow),
    /// The row names its subject but one of its times cannot be read. Work that
    /// runs each subject under its own attempt record fails this subject alone
    /// and still runs every other row.
    Unreadable {
        key: crate::InstanceKey,
        reason: CorruptReason,
    },
    /// The row's subject itself cannot be read (stored as a blob, say), so no
    /// record can be charged for it. The Engine's indexed due lists never return
    /// such a row and the alarm never wakes for one; a row read any other way that
    /// cannot name its subject is this. Work that runs each subject under its own
    /// attempt record skips it and still runs every other row.
    UnreadableSubject { reason: CorruptReason },
}

/// Every entry as a due row, or the first unreadable row's reason: for work whose
/// rows share one attempt record, an unreadable row fails the whole list.
pub fn readable_due_rows(entries: Vec<DueEntry>) -> Result<Vec<DueRow>, CorruptReason> {
    entries
        .into_iter()
        .map(|entry| match entry {
            DueEntry::Due(row) => Ok(row),
            DueEntry::Unreadable { reason, .. } | DueEntry::UnreadableSubject { reason } => {
                Err(reason)
            }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum DueQueryError {
    #[error("the due horizon is outside the portable time range")]
    HorizonOutOfRange,
    #[error("the due cap is outside the portable integer range")]
    CapOutOfRange,
}

/// The checked SELECT belonging to each timed owner.
#[cfg_attr(
    not(feature = "test-support"),
    doc = "The fixture probe cannot be requested in a production build.

```compile_fail,E0599
use central_engine_model::DueListKind;
let _ = DueListKind::Probes;
```"
)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DueListKind {
    Wakes,
    Schedules,
    DirectMessages,
    SystemExpiries,
    ApprovalExpiries,
    NoticeWindows,
    /// S4a wakes whose next occurrence or end time is due.
    S4aWakes,
    /// S4a wake deliveries whose single retry is due.
    S4aWakeDeliveries,
    S4bSchedules,
    S4bScheduleRuns,
    /// MCP tool approvals whose pending expiry or consume deadline is due.
    McpToolApprovals,
    /// Armed MCP operations whose armed deadline is due.
    McpOperations,
    WorkspaceDrains,
    #[cfg(feature = "test-support")]
    Probes,
}

impl DueListKind {
    pub const fn machine_kind(self) -> &'static str {
        match self {
            Self::Wakes => "wake_timer",
            Self::Schedules => "automation_timer",
            Self::DirectMessages => "direct_message",
            Self::SystemExpiries => "system_message_expiry",
            Self::ApprovalExpiries => "approval_request",
            Self::NoticeWindows => "notice_window",
            Self::S4aWakes => "s4a_wake",
            Self::S4aWakeDeliveries => "s4a_wake_delivery",
            Self::S4bSchedules => "s4b_schedule",
            Self::S4bScheduleRuns => "s4b_schedule_run",
            Self::McpToolApprovals => "mcp_tool_approval",
            Self::McpOperations => "mcp_operation",
            Self::WorkspaceDrains => "workspace_drain",
            #[cfg(feature = "test-support")]
            Self::Probes => "engine_probe",
        }
    }
}

/// An owner SELECT and its portable integer bindings.
///
/// Runtime callers cannot supply alternate SQL to a checked list.
/// ```compile_fail,E0308
/// use central_engine_model::{EngineTime, due_list_query};
/// let _ = due_list_query("SELECT * FROM nonexistent_table", EngineTime::UNIX_EPOCH, 250);
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DueListQuery {
    kind: DueListKind,
    horizon: SafeInteger,
    cap: SafeInteger,
}

impl DueListQuery {
    pub const fn kind(self) -> DueListKind {
        self.kind
    }

    /// The horizon and per-kind cap bind in this order to ?1 and ?2.
    pub const fn bindings(self) -> (i64, i64) {
        (self.horizon.get(), self.cap.get())
    }
}

pub fn due_list_query(
    kind: DueListKind,
    horizon: EngineTime,
    per_kind_cap: usize,
) -> Result<DueListQuery, DueQueryError> {
    if !supported_time(horizon) {
        return Err(DueQueryError::HorizonOutOfRange);
    }
    let horizon = SafeInteger::new(horizon.timestamp_millis())
        .map_err(|_| DueQueryError::HorizonOutOfRange)?;
    let cap = i64::try_from(per_kind_cap)
        .ok()
        .and_then(|cap| SafeInteger::new(cap).ok())
        .ok_or(DueQueryError::CapOutOfRange)?;
    Ok(DueListQuery { kind, horizon, cap })
}
