//! Apply a machine's typed machine-link calls through its organization's storage owner.
#![forbid(unsafe_code)]

mod apply_failure;
mod approval_applying_time;
mod approval_authority_end;
mod approval_deadline;
mod approval_delivery;
mod approval_dispatch;
#[cfg(feature = "test-support")]
mod approval_fixture;
mod approval_notice_recovery;
pub mod approval_renewal;
mod approval_round;
mod approval_round_offers;
pub use approval_round::{ApprovalTry, SocketApprovalRounds};
mod approval_transaction;
#[cfg(feature = "test-support")]
mod approval_write_probe;
#[cfg(test)]
mod composition_test_store;
mod organization_dispatch;
mod organization_loan;
mod parent_session_dispatch;
mod schedule_dispatch;
mod session_applying_adapters;
#[cfg(feature = "test-support")]
mod session_list_fixture;
mod session_reattach_dispatch;
mod wake_dispatch;

pub use apply_failure::{
    OrganizationLoanFailure, SessionApplyFailure, SessionApplyFault, SessionApplyResult,
    SessionApplySuccess, SessionWiringFault,
};
pub use approval_delivery::{
    ApplyEndingAnswer, ApprovalAttemptEnd, ApprovalDeliveryTransport, ApprovalMacCall,
    ApprovalMacCallSkip, EndingSendOutcome, SelectedApprovalSocket,
};
#[cfg(feature = "test-support")]
pub use approval_round::FixtureMacDeliveryEvent;
pub use approval_transaction::{
    ApprovalAlarmPublication, ApprovalStatementLoan, ApprovalTransactionFailure,
    ApprovalTransactionFuture, CommittedApprovalApply, EngineAlarmMarking,
    OrganizationApprovalTransactions,
};
#[cfg(feature = "test-support")]
pub use approval_write_probe::{ApprovalWriteLoan, ApprovalWriteProbe, ProbedApprovalExecutor};
pub use organization_dispatch::{OrganizationLinkDispatcher, SessionEntropyUnavailable};
pub use organization_loan::{
    OrganizationLoan, OrganizationSessionTransactions, SessionApplyFuture,
};

#[cfg(feature = "test-support")]
pub use apply_failure::inject_registered_reply_fault;
#[cfg(feature = "test-support")]
pub use session_list_fixture::list_organization_sessions_for_test;

pub type NoticeAnswer = Result<
    central_link_protocol::approval_rpc::ApprovalNoticeReply,
    central_link_protocol::LinkCallRefusal,
>;
pub use fleet_approvals::CommittedApprovalNotice;

#[path = "schedules/schedule_grants.rs"]
mod schedule_grants;
pub use schedule_grants::ScheduleGrants;
