//! Rust-only projection of the Central calls a Mac can start as work.
#![deny(clippy::wildcard_enum_match_arm)]

use std::fmt;

use fleet_rpc::{CorrelatedRpc, Envelope, IndependentReplyRpc};

use crate::{
    CentralCall, CentralCallReply, CentralLinkRpc,
    approval_rpc::{
        ActivateApprovalLeaseAckRpc, DecideApprovalAsSessionRpc, ExpireApprovalLeaseRpc,
        ListApprovalsForSessionRpc, PassOnApprovalForSessionRpc, RaiseApprovalRpc,
        ReadApprovalForSessionRpc, StopApprovalRpc,
    },
    keep_warm_rpc::KeepWarmCommandRpc,
    machine_workspaces_rpc::ReadMachineWorkspacesRpc,
    message_wait_rpc::{MessageStatusDetailRpc, ReportMessageWaitsRpc},
    schedule_rpc::{ReportScheduleRunOutcomeRpc, ScheduleCommandRpc},
    session_action_approval_rpc::SessionActionApprovalRpc,
    session_create_rpc::CreateSessionRpc,
    session_lifecycle_rpc::CheckSessionStartEligibilityRpc,
    session_lifecycle_rpc::{
        CloseSessionRpc, EndFleetSessionRpc, EndedSessionsSinceRpc, ListClosedMachineSessionsRpc,
        PromoteEphemeralSessionRpc, ReattachSessionRpc, RegisterFleetSessionRpc, ReopenSessionRpc,
        UpdateSessionTitleRpc,
    },
    session_remote_ops_rpc::{
        ControlRemoteSessionRpc, ListWorkspaceSessionsRpc, PromptRemoteSessionRpc,
        ReadMachineSessionControlStateRpc, ReadRemotePromptPartRpc, ReportRemotePromptOutcomeRpc,
        StageRemotePromptPartRpc,
    },
    wake_rpc::{WaitWakeFirstFireRpc, WakeCommandRpc},
};

mod sealed {
    pub trait Work {}
    pub trait CatchUp {}
}

/// The authority attached to the lease used by a registered Mac socket.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkLinkEnrollment {
    pub machine_id: workspace_ids::MachineId,
    pub organization_id: fleet_identity_protocol::OrganizationId,
    pub enrollment_id: fleet_identity_protocol::EnrollmentId,
}

/// A registered RPC that the Mac's work lane can start.
///
/// ```compile_fail,E0277
/// use central_link_protocol::{MacWorkRpc, approval_rpc::RegisterRunRpc};
/// fn mac_work<Rpc: MacWorkRpc>() {}
/// mac_work::<RegisterRunRpc>();
/// ```
///
/// ```compile_fail,E0277
/// use central_link_protocol::{MacWorkRpc, person_link_rpc::ListPersonApprovalsRpc};
/// fn mac_work<Rpc: MacWorkRpc>() {}
/// mac_work::<ListPersonApprovalsRpc>();
/// ```
///
/// ```compile_fail,E0277
/// use central_link_protocol::{MacWorkRpc, session_lifecycle_rpc::EndedSessionsSinceRpc};
/// fn ordinary<R: MacWorkRpc>() {}
/// ordinary::<EndedSessionsSinceRpc>();
/// ```
///
/// ```compile_fail,E0277
/// use central_link_protocol::{MacWorkRpc, session_lifecycle_rpc::ListClosedMachineSessionsRpc};
/// fn ordinary<R: MacWorkRpc>() {}
/// ordinary::<ListClosedMachineSessionsRpc>();
/// ```
///
/// ```compile_fail,E0277
/// use central_link_protocol::{MacWorkRpc, session_remote_ops_rpc::ReadMachineSessionControlStateRpc};
/// fn ordinary<R: MacWorkRpc>() {}
/// ordinary::<ReadMachineSessionControlStateRpc>();
/// ```
pub trait MacWorkRpc: CentralLinkRpc + sealed::Work {
    fn work_request(target: Self::Target, body: Self::Request) -> MacWorkCall {
        MacWorkCall(Self::request(Envelope { target, body }))
    }

    fn take_work_reply(reply: MacWorkReply) -> Option<Self::Reply> {
        Self::take_reply(reply.0).map(|envelope| envelope.body)
    }
}

/// Session recovery reads share reply validation with ordinary work but require a permit.
pub trait ReconnectCatchUpRpc: CentralLinkRpc + sealed::CatchUp {
    fn recovery_request(target: Self::Target, body: Self::Request) -> MacWorkCall {
        MacWorkCall(Self::request(Envelope { target, body }))
    }

    fn take_recovery_reply(reply: MacWorkReply) -> Option<Self::Reply> {
        Self::take_reply(reply.0).map(|envelope| envelope.body)
    }
}

/// The owner of a Central call outside the Mac work lane.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum NonMacWorkCall {
    #[error("run registration belongs to the link driver")]
    Registration,
    #[error("this call belongs to the person link")]
    Person,
}

/// A bounded diagnostic for a reply that must leave its call waiting.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum MacReplyMismatch {
    #[error("reply kind does not match the call")]
    WrongKind,
    #[error("reply target does not match the call")]
    WrongTarget,
    #[error("reply is invalid for the originating request")]
    InvalidForRequest,
}

/// A reply whose kind, target, and request-dependent constraints have been checked.
#[derive(Clone)]
pub struct MacWorkReply(CentralCallReply);

impl MacWorkReply {
    /// Session mutation answers also bind the physical carrier's machine.
    pub fn matches_machine(&self, machine: &workspace_ids::MachineId) -> bool {
        use fleet_identity_protocol::{EndFleetSessionReply, RegisterFleetSessionReply};

        if let CentralCallReply::RegisterFleetSession(envelope) = &self.0
            && let RegisterFleetSessionReply::Registered { address, .. } = &envelope.body
        {
            return &address.machine_id == machine;
        }
        if let CentralCallReply::CloseSession(envelope) = &self.0 {
            return envelope
                .body
                .target()
                .is_none_or(|(_, address)| &address.machine_id == machine);
        }
        if let CentralCallReply::ReopenSession(envelope) = &self.0 {
            return envelope
                .body
                .target()
                .is_none_or(|(_, address)| &address.machine_id == machine);
        }
        if let CentralCallReply::EndFleetSession(envelope) = &self.0 {
            return match &envelope.body {
                EndFleetSessionReply::Settled { address, .. }
                | EndFleetSessionReply::AlreadySettled { address, .. } => {
                    &address.machine_id == machine
                }
                EndFleetSessionReply::NoSuchSession {} => true,
            };
        }
        true
    }
}

impl fmt::Debug for MacWorkReply {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("MacWorkReply")
    }
}

macro_rules! mac_work_calls {
    ($( $variant:ident($marker:ty, $check:ident) ),+ ; $( $recovery:ident($read:ty) ),+ $(,)?) => {
        /// A Rust-only request for the Mac work lane.
        pub struct MacWorkCall(CentralCall);

        /// The reply constraints captured from a request before it enters the writer.
        pub struct MacReplyExpectation(WorkReplyCheck);

        enum WorkReplyCheck {
            $( $variant($check<$marker>), )+
            $( $recovery(IndependentCheck<$read>), )+
        }

        impl MacWorkCall {
            /// Build the wire request and the expectation at the same boundary.
            pub fn prepare(self) -> Result<(CentralCall, MacReplyExpectation), NonMacWorkCall> {
                let expectation = MacReplyExpectation::from_request(&self.0)?;
                Ok((self.0, expectation))
            }
        }

        impl MacReplyExpectation {
            pub fn check(&self, reply: CentralCallReply) -> Result<MacWorkReply, MacReplyMismatch> {
                match &self.0 {
                    $( WorkReplyCheck::$variant(check) => check.check(reply), )+
                    $( WorkReplyCheck::$recovery(check) => check.check(reply), )+
                }.map(MacWorkReply)
            }
        }

        $(
            impl sealed::Work for $marker {}

            impl MacWorkRpc for $marker {}
        )+
        $(
            impl sealed::CatchUp for $read {}
            impl ReconnectCatchUpRpc for $read {}
        )+
    };
}

mac_work_calls! {
    ActivateApprovalLeaseAck(ActivateApprovalLeaseAckRpc, IndependentCheck),
    ExpireApprovalLease(ExpireApprovalLeaseRpc, IndependentCheck),
    Raise(RaiseApprovalRpc, IndependentCheck),
    Stop(StopApprovalRpc, IndependentCheck),
    ListApprovalsForSession(ListApprovalsForSessionRpc, IndependentCheck),
    ReadApprovalForSession(ReadApprovalForSessionRpc, IndependentCheck),
    DecideApprovalAsSession(DecideApprovalAsSessionRpc, IndependentCheck),
    PassOnApproval(PassOnApprovalForSessionRpc, IndependentCheck),
    ReadMachineWorkspaces(ReadMachineWorkspacesRpc, IndependentCheck),
    CheckSessionStartEligibility(CheckSessionStartEligibilityRpc, CorrelatedCheck),
    RegisterFleetSession(RegisterFleetSessionRpc, CorrelatedCheck),
    CloseSession(CloseSessionRpc, CorrelatedCheck),
    ReopenSession(ReopenSessionRpc, CorrelatedCheck),
    EndFleetSession(EndFleetSessionRpc, CorrelatedCheck),
    UpdateSessionTitle(UpdateSessionTitleRpc, IndependentCheck),
    PromoteEphemeralSession(PromoteEphemeralSessionRpc, IndependentCheck),
    ListWorkspaceSessions(ListWorkspaceSessionsRpc, IndependentCheck),
    ControlRemoteSession(ControlRemoteSessionRpc, IndependentCheck),
    StageRemotePromptPart(StageRemotePromptPartRpc, IndependentCheck),
    PromptRemoteSession(PromptRemoteSessionRpc, IndependentCheck),
    ReadRemotePromptPart(ReadRemotePromptPartRpc, IndependentCheck),
    ReportRemotePromptOutcome(ReportRemotePromptOutcomeRpc, IndependentCheck),
    CreateSession(CreateSessionRpc, IndependentCheck),
    ReattachSession(ReattachSessionRpc, CorrelatedCheck),
    ReportMessageWaits(ReportMessageWaitsRpc, IndependentCheck),
    MessageStatusDetail(MessageStatusDetailRpc, IndependentCheck),
    WakeCommand(WakeCommandRpc, CorrelatedCheck),
    ScheduleCommand(ScheduleCommandRpc, CorrelatedCheck),
    ReportScheduleRunOutcome(ReportScheduleRunOutcomeRpc, CorrelatedCheck),
    WaitWakeFirstFire(WaitWakeFirstFireRpc, CorrelatedCheck),
    KeepWarmCommand(KeepWarmCommandRpc, CorrelatedCheck),
    SessionActionApproval(SessionActionApprovalRpc, IndependentCheck);
    ListClosedMachineSessions(ListClosedMachineSessionsRpc),
    EndedSessionsSince(EndedSessionsSinceRpc),
    ReadMachineSessionControlState(ReadMachineSessionControlStateRpc),
}

impl MacReplyExpectation {
    fn from_request(call: &CentralCall) -> Result<Self, NonMacWorkCall> {
        use WorkReplyCheck as Check;

        let check = match call {
            CentralCall::ActivateApprovalLeaseAck(request) => {
                Check::ActivateApprovalLeaseAck(IndependentCheck::from_request(request))
            }
            CentralCall::ExpireApprovalLease(request) => {
                Check::ExpireApprovalLease(IndependentCheck::from_request(request))
            }
            CentralCall::Raise(request) => Check::Raise(IndependentCheck::from_request(request)),
            CentralCall::Stop(request) => Check::Stop(IndependentCheck::from_request(request)),
            CentralCall::ListApprovalsForSession(request) => {
                Check::ListApprovalsForSession(IndependentCheck::from_request(request))
            }
            CentralCall::ReadApprovalForSession(request) => {
                Check::ReadApprovalForSession(IndependentCheck::from_request(request))
            }
            CentralCall::DecideApprovalAsSession(request) => {
                Check::DecideApprovalAsSession(IndependentCheck::from_request(request))
            }
            CentralCall::PassOnApproval(request) => {
                Check::PassOnApproval(IndependentCheck::from_request(request))
            }
            CentralCall::ReadMachineWorkspaces(request) => {
                Check::ReadMachineWorkspaces(IndependentCheck::from_request(request))
            }
            CentralCall::CheckSessionStartEligibility(request) => {
                Check::CheckSessionStartEligibility(CorrelatedCheck::from_request(request))
            }
            CentralCall::RegisterFleetSession(request) => {
                Check::RegisterFleetSession(CorrelatedCheck::from_request(request))
            }
            CentralCall::CloseSession(request) => {
                Check::CloseSession(CorrelatedCheck::from_request(request))
            }
            CentralCall::ReopenSession(request) => {
                Check::ReopenSession(CorrelatedCheck::from_request(request))
            }
            CentralCall::ListClosedMachineSessions(request) => {
                Check::ListClosedMachineSessions(IndependentCheck::from_request(request))
            }
            CentralCall::EndFleetSession(request) => {
                Check::EndFleetSession(CorrelatedCheck::from_request(request))
            }
            CentralCall::EndedSessionsSince(request) => {
                Check::EndedSessionsSince(IndependentCheck::from_request(request))
            }
            CentralCall::UpdateSessionTitle(request) => {
                Check::UpdateSessionTitle(IndependentCheck::from_request(request))
            }
            CentralCall::PromoteEphemeralSession(request) => {
                Check::PromoteEphemeralSession(IndependentCheck::from_request(request))
            }
            CentralCall::ListWorkspaceSessions(request) => {
                Check::ListWorkspaceSessions(IndependentCheck::from_request(request))
            }
            CentralCall::ControlRemoteSession(request) => {
                Check::ControlRemoteSession(IndependentCheck::from_request(request))
            }
            CentralCall::ReadMachineSessionControlState(request) => {
                Check::ReadMachineSessionControlState(IndependentCheck::from_request(request))
            }
            CentralCall::StageRemotePromptPart(request) => {
                Check::StageRemotePromptPart(IndependentCheck::from_request(request))
            }
            CentralCall::PromptRemoteSession(request) => {
                Check::PromptRemoteSession(IndependentCheck::from_request(request))
            }
            CentralCall::ReadRemotePromptPart(request) => {
                Check::ReadRemotePromptPart(IndependentCheck::from_request(request))
            }
            CentralCall::ReportRemotePromptOutcome(request) => {
                Check::ReportRemotePromptOutcome(IndependentCheck::from_request(request))
            }
            CentralCall::CreateSession(request) => {
                Check::CreateSession(IndependentCheck::from_request(request))
            }
            CentralCall::ReattachSession(request) => {
                Check::ReattachSession(CorrelatedCheck::from_request(request))
            }
            CentralCall::ReportMessageWaits(request) => {
                Check::ReportMessageWaits(IndependentCheck::from_request(request))
            }
            CentralCall::MessageStatusDetail(request) => {
                Check::MessageStatusDetail(IndependentCheck::from_request(request))
            }
            CentralCall::WakeCommand(request) => {
                Check::WakeCommand(CorrelatedCheck::from_request(request))
            }
            CentralCall::WaitWakeFirstFire(request) => {
                Check::WaitWakeFirstFire(CorrelatedCheck::from_request(request))
            }
            CentralCall::ScheduleCommand(request) => {
                Check::ScheduleCommand(CorrelatedCheck::from_request(request))
            }
            CentralCall::ReportScheduleRunOutcome(request) => {
                Check::ReportScheduleRunOutcome(CorrelatedCheck::from_request(request))
            }
            CentralCall::KeepWarmCommand(request) => {
                Check::KeepWarmCommand(CorrelatedCheck::from_request(request))
            }
            CentralCall::SessionActionApproval(request) => {
                Check::SessionActionApproval(IndependentCheck::from_request(request))
            }
            CentralCall::RegisterRun(_) => return Err(NonMacWorkCall::Registration),
            CentralCall::ListOrganizationWorkspaces(_)
            | CentralCall::CreateOrganizationWorkspace(_)
            | CentralCall::LookupOrganizationWorkspace(_)
            | CentralCall::OrganizationTicketSigningKeys(_)
            | CentralCall::ReadOrganizationChangeRecords(_)
            | CentralCall::GrantApprovalLease(_)
            | CentralCall::RevokeApprovalLease(_)
            | CentralCall::ListApprovalLeases(_)
            | CentralCall::ListPersonApprovals(_)
            | CentralCall::ReadPersonApproval(_)
            | CentralCall::DecidePersonApproval(_)
            | CentralCall::RecordOwnerDecision(_)
            | CentralCall::RevokeOrganizationMachineEnrollment(_)
            | CentralCall::EngineRepair(_)
            | CentralCall::ListOrganizationMachines(_)
            | CentralCall::SetMachineWorkspaceAllowance(_)
            | CentralCall::WorkspaceCollaboration(_)
            | CentralCall::WorkspaceBot(_)
            | CentralCall::WorkspaceMembership(_)
            | CentralCall::WorkspaceJoinRequest(_)
            | CentralCall::UpdateOrgWorkspaceSettings(_)
            | CentralCall::PersonSessionApproval(_)
            | CentralCall::PersonListSchedules(_)
            | CentralCall::PersonDisableSchedule(_)
            | CentralCall::PersonManageSchedule(_)
            | CentralCall::PersonEnableSchedule(_)
            | CentralCall::PersonListRetiredWakes(_)
            | CentralCall::PersonRetryWakeDelivery(_)
            | CentralCall::PersonDiscardWakeDelivery(_)
            | CentralCall::PersonDeleteWorkLogText(_)
            | CentralCall::PersonCloseSession(_)
            | CentralCall::PersonReopenSession(_)
            | CentralCall::ListPersonSessions(_)
            | CentralCall::IssueMachineCapabilityTicket(_)
            | CentralCall::ListWorkspaceThreads(_)
            | CentralCall::ListThreadPosts(_)
            | CentralCall::PostToThread(_)
            | CentralCall::FetchPersonInbox(_)
            | CentralCall::SendPersonDirectNudge(_)
            | CentralCall::AuthorizeSessionReattachment(_)
            | CentralCall::McpPerson(_) => {
                return Err(NonMacWorkCall::Person);
            }
        };
        Ok(Self(check))
    }
}

struct IndependentCheck<Marker: IndependentReplyRpc> {
    target: Marker::Target,
}

impl<Marker: CentralLinkRpc + IndependentReplyRpc> IndependentCheck<Marker> {
    fn from_request(request: &Envelope<Marker::Target, Marker::Request>) -> Self {
        Self {
            target: request.target.clone(),
        }
    }

    fn check(&self, reply: CentralCallReply) -> Result<CentralCallReply, MacReplyMismatch> {
        let envelope = matching_envelope::<Marker>(&self.target, reply)?;
        Ok(Marker::reply(envelope))
    }
}

struct CorrelatedCheck<Marker: CorrelatedRpc> {
    target: Marker::Target,
    context: Marker::ReplyContext,
}

impl<Marker: CentralLinkRpc + CorrelatedRpc> CorrelatedCheck<Marker>
where
    Marker::ReplyContext: Clone,
{
    fn from_request(request: &Envelope<Marker::Target, Marker::Request>) -> Self {
        Self {
            target: request.target.clone(),
            context: Marker::reply_context(&request.body),
        }
    }

    fn check(&self, reply: CentralCallReply) -> Result<CentralCallReply, MacReplyMismatch> {
        let envelope = matching_envelope::<Marker>(&self.target, reply)?;
        let checked = Marker::check_reply(self.context.clone(), envelope.body)
            .map_err(|_| MacReplyMismatch::InvalidForRequest)?;
        Ok(Marker::reply(Envelope {
            target: envelope.target,
            body: Marker::into_wire(checked),
        }))
    }
}

fn matching_envelope<Marker: CentralLinkRpc>(
    expected: &Marker::Target,
    reply: CentralCallReply,
) -> Result<Envelope<Marker::Target, Marker::Reply>, MacReplyMismatch> {
    let envelope = Marker::take_reply(reply).ok_or(MacReplyMismatch::WrongKind)?;
    if &envelope.target != expected {
        return Err(MacReplyMismatch::WrongTarget);
    }
    Ok(envelope)
}

#[cfg(test)]
#[path = "mac_work_call_test.rs"]
mod tests;
