//! Supervision and composition for one Router's message system.

pub mod approval_link;
pub mod approval_notice_driver;
pub mod approval_tool_port;
mod central_tool_port;
mod central_work_port;
mod interpreter;
pub mod keep_warm_tool_port;
mod mac_call_demux;
#[path = "machine_change_notice/mod.rs"]
mod machine_change_notice_driver;
pub use machine_change_notice_driver::{
    KeepWarmInvalidation, KeepWarmPushWake, SessionAdmissionApprovedPort,
};
mod machine;
mod message_events;
mod message_front;
mod message_system;
mod message_tool_port;
mod message_unit;
mod message_wait_link;
mod outgoing_write_projection;
mod protocol;
pub mod remote_create_port;
pub mod remote_session_ops_port;
mod schedule_attempt_book;
mod schedule_kept_outcomes;
mod schedule_run_driver;
pub mod schedule_run_port;
mod schedule_run_reporter;
pub mod schedule_tool_port;
mod session_admission_approved_driver;
mod silent_write_logging;
mod status;
mod status_reason;
mod stop_part;
mod teardown;
mod transition_table;
pub mod wake_tool_port;
pub use switchboard_message_custody::session_proof;

#[cfg(all(feature = "test-support", debug_assertions))]
pub mod test_support;

pub use approval_link::ApprovalLinkBridge;
pub use central_work_port::{
    CallEnding, CallNotReached, CatchUpPermit, CentralWorkNextMove, CentralWorkOutcome,
    CentralWorkPort, CentralWorkRefusal, CentralWorkRefusalStatus, RegisteredLinkWatcher,
    RegisteredWorkLink, SessionControlPushWake, WorkLinkEnrollment,
};
pub use interpreter::{CloseReport, MessageRoots};
pub use machine::{ObservationPhase, State, Supervisor, SupervisorError};
pub use message_events::{CustodyEventLog, MessageSystemEvents};
pub use message_front::MessageFront;
pub use message_system::MessageSystem;
pub use protocol::{
    ActiveEnrollment, Effect, EnrollmentId, EnrollmentPair, Event, Fault, Front, FrontRefusal,
    Generation, LeaseStopResult, Metadata, OrganizationId, PairError, ReadId, StopBudgets,
    StopReport, StopResult, StopTarget, UnitPiece,
};
pub use status::{MessageSystemObservation, MessageSystemStatus, message_system_status};
pub use status_reason::MessageSystemReason;
pub use switchboard_central_link::owed_work::OwedWorkSlot;
pub use teardown::{EnrollmentDuringDrain, QuiesceReason, Quiescing};

pub use switchboard_machine_core_store::{
    MACHINE_LOCAL_DATABASE, pending_session_admission_store, workspace_default_store,
};
