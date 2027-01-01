#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Mac-side approval custody service executing the pure run-gate and wait state machines.

#[path = "approval_leases/countdown.rs"]
pub mod approval_lease_countdown;
mod approval_retry;
mod executor;
mod executor_gate;
mod owner_bindings;
mod ports;
mod service;
mod state;
mod wait_log;

pub use approval_request_protocol::{
    DeliverEndingReply, DeliverEndingRequest, Raise, RaiseReply, RegisterRunReply, StopReply,
    StopRequest,
};
pub use owner_bindings::SessionOwnerApprovalBindings;
pub use ports::{
    ApprovalCustodyLinkCallbacks, ApprovalIdMint, ApprovalLinkPort, ApprovalSessionRecordPort,
    ClockApprovalIdMint, CustodyObserver, LinkDispatch, NoopCustodyObserver,
    RecordedEndingConflict,
};
pub use service::ApprovalCustodyService;
pub use wait_log::{
    ApprovalWaitForceCallbacks, ApprovalWaitLogPort, WaitForceOutcome, WaitLogClose, WaitLogLink,
    WaitLogOpen,
};

pub use switchboard_approval_holder::waiting_request::{
    LinkAttemptDisposition, LinkCallAnswer, WriterOutcome,
};
pub use switchboard_approval_ports::WaitingRequestId;
pub use switchboard_run_gate::{
    AuthorityEnd, CallAttempt, CallKey, DialAttempt, LinkAttempt, RunAuthority, RunGateEvent,
};
pub use workspace_ids::RouterRunId;
