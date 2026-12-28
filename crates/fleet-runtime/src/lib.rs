//! Organization-scoped execution using the host's injected capabilities.
#![forbid(unsafe_code)]

mod alarm_decision;
mod alarm_schedule;
mod clock_ids;
mod due_batch_state;
mod fleet_runtime;
#[cfg(feature = "test-support")]
mod pause_points;
#[cfg(feature = "test-support")]
mod test_faults;
mod turn_release;
pub mod workspace_request_log;
mod workspace_turns;
pub use turn_release::{BusyTurn, ReplyTurns};

pub use alarm_decision::engine_alarm_decider;
pub use alarm_schedule::{AlarmDeadline, AlarmPublicationStatus, AlarmSchedule};
pub use clock_ids::ClockIds;
pub use due_batch_state::DueBatchState;
#[cfg(feature = "test-support")]
pub use due_batch_state::DueUnitStart;
#[cfg(feature = "test-support")]
pub use fleet_runtime::PendingReplyDrain;
pub use fleet_runtime::{FleetRuntime, TurnGuard};
#[cfg(feature = "test-support")]
pub use pause_points::{HeldPause, PausePoint, PausePoints};
#[cfg(feature = "test-support")]
pub use test_faults::{
    DirectMarkAnswerLoss, EngineCommitFault, EngineCommitFaultKind, EngineReadFault,
    LegacyUnitInvocations, NoticeRead, TestFaults, WorkspaceReadStage,
};
pub use workspace_turns::{WorkspaceTurn, WorkspaceTurns};
