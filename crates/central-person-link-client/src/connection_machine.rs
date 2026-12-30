#![deny(clippy::wildcard_enum_match_arm)]

use approval_request_protocol::{ApprovalDecideReply, ApprovalListReply, ApprovalReadReply};
use central_link_protocol::{
    CentralCall, CentralCallReply, CentralLinkRpc, CorrelationId, TypedCallResult,
    owner_decision_rpc::{OwnerDecisionReply, OwnerDecisionRequest, RecordOwnerDecisionRpc},
    person_link_rpc::{
        CreateOrganizationWorkspace, CreateOrganizationWorkspaceResult,
        CreateOrganizationWorkspaceRpc, DecidePersonApproval, DecidePersonApprovalRpc,
        EngineRepairRpc, ListOrganizationMachines, ListOrganizationMachinesRpc,
        ListOrganizationWorkspaces, ListOrganizationWorkspacesRpc, ListPersonApprovals,
        ListPersonApprovalsRpc, ListPersonSessions, ListPersonSessionsRpc,
        OrganizationEngineRepairReply, OrganizationEngineRepairRequest, OrganizationMachinePage,
        OrganizationWorkspacePage, PersonCloseSessionRpc, PersonReopenSessionRpc,
        PersonSessionControlReply, PersonSessionPage, PersonSessionTarget, ReadPersonApproval,
        ReadPersonApprovalRpc, RevokeOrganizationMachineEnrollment,
        RevokeOrganizationMachineEnrollmentResult, RevokeOrganizationMachineEnrollmentRpc,
        SetMachineWorkspaceAllowance, SetMachineWorkspaceAllowanceResult,
        SetMachineWorkspaceAllowanceRpc, WorkspaceBotOperation, WorkspaceBotResult,
        WorkspaceBotRpc, WorkspaceCollaborationOperation, WorkspaceCollaborationResult,
        WorkspaceCollaborationRpc, WorkspaceMembershipReply, WorkspaceMembershipRequest,
        WorkspaceMembershipRpc,
    },
    session_create_rpc::{CreateRemoteSessionReply, CreateRemoteSessionRequest, CreateSessionRpc},
};
use central_link_protocol::{
    person_link_rpc::{
        PersonDeleteWorkLogText, PersonDeleteWorkLogTextReply, PersonDeleteWorkLogTextRpc,
        PersonDisableScheduleRpc, PersonDiscardWakeDeliveryRpc, PersonEnableScheduleRpc,
        PersonListRetiredWakes, PersonListRetiredWakesRpc, PersonListSchedules,
        PersonListSchedulesRpc, PersonManageScheduleRpc, PersonRetiredWakesPage,
        PersonRetryWakeDeliveryRpc, PersonScheduleChange, PersonScheduleManagement,
        PersonWakeDeliveryChange,
    },
    schedule_rpc::ScheduleReplyExpectation,
    wake_rpc::WakeReplyExpectation,
};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
use workspace_model::{s4a_wake_wire::WakeResult, s4b_schedule_wire::ScheduleResult};

use crate::PersonLinkError;

pub(crate) type AddressedPersonCall = Envelope<OrganizationId, PersonCall>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PersonCall {
    DeleteWorkLogText(PersonDeleteWorkLogText),
    ListSchedules(PersonListSchedules),
    DisableSchedule(PersonScheduleChange),
    ManageSchedule(PersonScheduleManagement),
    EnableSchedule(PersonScheduleChange),
    ListRetiredWakes(PersonListRetiredWakes),
    RetryWakeDelivery(PersonWakeDeliveryChange),
    DiscardWakeDelivery(PersonWakeDeliveryChange),
    ListWorkspaces(ListOrganizationWorkspaces),
    CreateWorkspace(CreateOrganizationWorkspace),
    ListApprovals(ListPersonApprovals),
    ReadApproval(ReadPersonApproval),
    DecideApproval(DecidePersonApproval),
    EngineRepair(OrganizationEngineRepairRequest),
    RevokeMachine(RevokeOrganizationMachineEnrollment),
    ListMachines(ListOrganizationMachines),
    SetMachineWorkspaceAllowance(SetMachineWorkspaceAllowance),
    CloseSession(PersonSessionTarget),
    ReopenSession(PersonSessionTarget),
    ListSessions(ListPersonSessions),
    WorkspaceCollaboration(WorkspaceCollaborationOperation),
    WorkspaceBot(WorkspaceBotOperation),
    WorkspaceMembership(WorkspaceMembershipRequest),
    OwnerDecision(OwnerDecisionRequest),
    CreateSession(Box<CreateRemoteSessionRequest>),
}

#[derive(Debug)]
pub(crate) enum PersonReply {
    WorkLogDeletion(PersonDeleteWorkLogTextReply),
    Schedule(Box<ScheduleResult>),
    RetiredWakes(PersonRetiredWakesPage),
    WakeDelivery(Box<WakeResult>),
    Workspaces(OrganizationWorkspacePage),
    WorkspaceCreated(CreateOrganizationWorkspaceResult),
    Approvals(ApprovalListReply),
    Approval(Box<ApprovalReadReply>),
    Decision(ApprovalDecideReply),
    EngineRepair(OrganizationEngineRepairReply),
    MachineRevocation(RevokeOrganizationMachineEnrollmentResult),
    Machines(OrganizationMachinePage),
    MachineAllowance(SetMachineWorkspaceAllowanceResult),
    SessionControl(PersonSessionControlReply),
    Sessions(PersonSessionPage),
    WorkspaceCollaboration(Box<WorkspaceCollaborationResult>),
    WorkspaceBot(Box<WorkspaceBotResult>),
    WorkspaceMembership(Box<WorkspaceMembershipReply>),
    OwnerDecision(OwnerDecisionReply),
    SessionCreated(CreateRemoteSessionReply),
}

impl PersonCall {
    pub(crate) fn into_request(self, target: OrganizationId) -> CentralCall {
        match self {
            Self::DeleteWorkLogText(body) => {
                PersonDeleteWorkLogTextRpc::request(Envelope { target, body })
            }
            Self::ListSchedules(body) => PersonListSchedulesRpc::request(Envelope { target, body }),
            Self::DisableSchedule(body) => {
                PersonDisableScheduleRpc::request(Envelope { target, body })
            }
            Self::ManageSchedule(body) => {
                PersonManageScheduleRpc::request(Envelope { target, body })
            }
            Self::EnableSchedule(body) => {
                PersonEnableScheduleRpc::request(Envelope { target, body })
            }
            Self::ListRetiredWakes(body) => {
                PersonListRetiredWakesRpc::request(Envelope { target, body })
            }
            Self::RetryWakeDelivery(body) => {
                PersonRetryWakeDeliveryRpc::request(Envelope { target, body })
            }
            Self::DiscardWakeDelivery(body) => {
                PersonDiscardWakeDeliveryRpc::request(Envelope { target, body })
            }
            Self::ListWorkspaces(body) => {
                ListOrganizationWorkspacesRpc::request(Envelope { target, body })
            }
            Self::CreateWorkspace(body) => {
                CreateOrganizationWorkspaceRpc::request(Envelope { target, body })
            }
            Self::ListApprovals(body) => ListPersonApprovalsRpc::request(Envelope { target, body }),
            Self::ReadApproval(body) => ReadPersonApprovalRpc::request(Envelope { target, body }),
            Self::DecideApproval(body) => {
                DecidePersonApprovalRpc::request(Envelope { target, body })
            }
            Self::EngineRepair(body) => EngineRepairRpc::request(Envelope { target, body }),
            Self::RevokeMachine(body) => {
                RevokeOrganizationMachineEnrollmentRpc::request(Envelope { target, body })
            }
            Self::ListMachines(body) => {
                ListOrganizationMachinesRpc::request(Envelope { target, body })
            }
            Self::SetMachineWorkspaceAllowance(body) => {
                SetMachineWorkspaceAllowanceRpc::request(Envelope { target, body })
            }
            Self::CloseSession(body) => PersonCloseSessionRpc::request(Envelope { target, body }),
            Self::ReopenSession(body) => PersonReopenSessionRpc::request(Envelope { target, body }),
            Self::ListSessions(body) => ListPersonSessionsRpc::request(Envelope { target, body }),
            Self::WorkspaceCollaboration(body) => {
                WorkspaceCollaborationRpc::request(Envelope { target, body })
            }
            Self::WorkspaceBot(body) => WorkspaceBotRpc::request(Envelope { target, body }),
            Self::WorkspaceMembership(body) => {
                WorkspaceMembershipRpc::request(Envelope { target, body })
            }
            Self::OwnerDecision(body) => RecordOwnerDecisionRpc::request(Envelope { target, body }),
            Self::CreateSession(body) => CreateSessionRpc::request(Envelope {
                target,
                body: *body,
            }),
        }
    }

    fn answer(
        &self,
        target: &OrganizationId,
        reply: CentralCallReply,
    ) -> Result<PersonReply, PersonLinkError> {
        match self {
            Self::DeleteWorkLogText(request) => {
                let answer = take_organization_reply::<PersonDeleteWorkLogTextRpc>(target, reply)?;
                if let PersonDeleteWorkLogTextReply::Deleted { entry_id } = &answer
                    && (entry_id != &request.entry_id || !request.confirm_permanent_delete)
                {
                    return Err(PersonLinkError::Protocol);
                }
                Ok(PersonReply::WorkLogDeletion(answer))
            }
            Self::ListRetiredWakes(request) => {
                let page = take_organization_reply::<PersonListRetiredWakesRpc>(target, reply)?;
                if !page.answers(request) {
                    return Err(PersonLinkError::Protocol);
                }
                Ok(PersonReply::RetiredWakes(page))
            }
            Self::ListSchedules(request) => {
                let answer = take_organization_reply::<PersonListSchedulesRpc>(target, reply)?;
                let checked = ScheduleReplyExpectation::from_operation(&request.operation())
                    .check(answer)
                    .map_err(|_| PersonLinkError::Protocol)?;
                Ok(PersonReply::Schedule(Box::new(checked.into_result())))
            }
            Self::DisableSchedule(request) => {
                let answer = take_organization_reply::<PersonDisableScheduleRpc>(target, reply)?;
                let checked = ScheduleReplyExpectation::from_operation(&request.disable())
                    .check(answer)
                    .map_err(|_| PersonLinkError::Protocol)?;
                Ok(PersonReply::Schedule(Box::new(checked.into_result())))
            }
            Self::ManageSchedule(request) => {
                let answer = take_organization_reply::<PersonManageScheduleRpc>(target, reply)?;
                let checked = ScheduleReplyExpectation::from_operation(&request.operation())
                    .check(answer)
                    .map_err(|_| PersonLinkError::Protocol)?;
                Ok(PersonReply::Schedule(Box::new(checked.into_result())))
            }
            Self::EnableSchedule(request) => {
                let answer = take_organization_reply::<PersonEnableScheduleRpc>(target, reply)?;
                let checked = ScheduleReplyExpectation::from_operation(&request.enable())
                    .check(answer)
                    .map_err(|_| PersonLinkError::Protocol)?;
                Ok(PersonReply::Schedule(Box::new(checked.into_result())))
            }
            Self::RetryWakeDelivery(request) => {
                let answer = take_organization_reply::<PersonRetryWakeDeliveryRpc>(target, reply)?;
                let checked = WakeReplyExpectation::from_operation(&request.retry())
                    .check(answer)
                    .map_err(|_| PersonLinkError::Protocol)?;
                Ok(PersonReply::WakeDelivery(Box::new(checked.into_result())))
            }
            Self::DiscardWakeDelivery(request) => {
                let answer =
                    take_organization_reply::<PersonDiscardWakeDeliveryRpc>(target, reply)?;
                let checked = WakeReplyExpectation::from_operation(&request.discard())
                    .check(answer)
                    .map_err(|_| PersonLinkError::Protocol)?;
                Ok(PersonReply::WakeDelivery(Box::new(checked.into_result())))
            }
            Self::ListWorkspaces(_) => {
                take_organization_reply::<ListOrganizationWorkspacesRpc>(target, reply)
                    .map(PersonReply::Workspaces)
            }
            Self::CreateWorkspace(_) => {
                take_organization_reply::<CreateOrganizationWorkspaceRpc>(target, reply)
                    .map(PersonReply::WorkspaceCreated)
            }
            Self::ListApprovals(_) => {
                take_organization_reply::<ListPersonApprovalsRpc>(target, reply)
                    .map(PersonReply::Approvals)
            }
            Self::ReadApproval(_) => {
                take_organization_reply::<ReadPersonApprovalRpc>(target, reply)
                    .map(PersonReply::Approval)
            }
            Self::DecideApproval(_) => {
                take_organization_reply::<DecidePersonApprovalRpc>(target, reply)
                    .map(PersonReply::Decision)
            }
            Self::RevokeMachine(_) => {
                take_organization_reply::<RevokeOrganizationMachineEnrollmentRpc>(target, reply)
                    .map(PersonReply::MachineRevocation)
            }
            Self::EngineRepair(request) => {
                use OrganizationEngineRepairReply as Reply;
                use OrganizationEngineRepairRequest as Request;
                let answer = take_organization_reply::<EngineRepairRpc>(target, reply)?;
                if matches!(
                    (request, &answer),
                    (_, Reply::Refused { .. })
                        | (Request::Health {}, Reply::Health { .. })
                        | (Request::ListRetired { .. }, Reply::Retired { .. })
                        | (Request::Retry { .. }, Reply::Retried {})
                        | (Request::Discard { .. }, Reply::Discarded {})
                ) {
                    Ok(PersonReply::EngineRepair(answer))
                } else {
                    Err(PersonLinkError::Protocol)
                }
            }
            Self::ListMachines(_) => {
                take_organization_reply::<ListOrganizationMachinesRpc>(target, reply)
                    .map(PersonReply::Machines)
            }
            Self::SetMachineWorkspaceAllowance(_) => {
                take_organization_reply::<SetMachineWorkspaceAllowanceRpc>(target, reply)
                    .map(PersonReply::MachineAllowance)
            }
            Self::CloseSession(_) => {
                take_organization_reply::<PersonCloseSessionRpc>(target, reply)
                    .map(PersonReply::SessionControl)
            }
            Self::ReopenSession(_) => {
                take_organization_reply::<PersonReopenSessionRpc>(target, reply)
                    .map(PersonReply::SessionControl)
            }
            Self::ListSessions(_) => {
                take_organization_reply::<ListPersonSessionsRpc>(target, reply)
                    .map(PersonReply::Sessions)
            }
            Self::WorkspaceCollaboration(_) => {
                take_organization_reply::<WorkspaceCollaborationRpc>(target, reply)
                    .map(PersonReply::WorkspaceCollaboration)
            }
            Self::WorkspaceBot(_) => take_organization_reply::<WorkspaceBotRpc>(target, reply)
                .map(PersonReply::WorkspaceBot),
            Self::WorkspaceMembership(_) => {
                take_organization_reply::<WorkspaceMembershipRpc>(target, reply)
                    .map(PersonReply::WorkspaceMembership)
            }
            Self::OwnerDecision(request) => {
                let answer = take_organization_reply::<RecordOwnerDecisionRpc>(target, reply)?;
                match &answer {
                    OwnerDecisionReply::Pending { proposal }
                        if proposal.entry_id != *request.entry_id() =>
                    {
                        return Err(PersonLinkError::Protocol);
                    }
                    OwnerDecisionReply::Pending { .. }
                        if matches!(request, OwnerDecisionRequest::Record { .. }) =>
                    {
                        return Err(PersonLinkError::Protocol);
                    }
                    OwnerDecisionReply::Recorded { entry_id } if entry_id != request.entry_id() => {
                        return Err(PersonLinkError::Protocol);
                    }
                    OwnerDecisionReply::Pending { .. }
                    | OwnerDecisionReply::Recorded { .. }
                    | OwnerDecisionReply::NotFound {}
                    | OwnerDecisionReply::Conflict {}
                    | OwnerDecisionReply::Refused { .. } => {}
                }
                Ok(PersonReply::OwnerDecision(answer))
            }
            Self::CreateSession(_) => take_organization_reply::<CreateSessionRpc>(target, reply)
                .map(PersonReply::SessionCreated),
        }
    }
}

fn take_organization_reply<Call: CentralLinkRpc<Target = OrganizationId>>(
    target: &OrganizationId,
    reply: CentralCallReply,
) -> Result<Call::Reply, PersonLinkError> {
    Call::take_reply(reply)
        .filter(|reply| &reply.target == target)
        .map(|reply| reply.body)
        .ok_or(PersonLinkError::Protocol)
}

#[derive(Clone)]
pub(crate) struct CallAttempt {
    pub call: AddressedPersonCall,
    pub correlation: CorrelationId,
}

#[derive(Clone)]
pub(crate) enum ConnectionState {
    Connecting(AddressedPersonCall),
    Connected(Option<CallAttempt>),
    ClosedByLifetime(AddressedPersonCall),
    Reconnecting(AddressedPersonCall),
    Refused(PersonLinkError),
}

#[derive(Clone)]
pub(crate) enum ConnectionEvent {
    Call(CallAttempt),
    Upgraded(CorrelationId),
    LifetimeClosed,
    SocketRetired,
    Reply {
        correlation: CorrelationId,
        result: Box<TypedCallResult<CentralCallReply>>,
    },
    Failed(PersonLinkError),
}

pub(crate) enum ConnectionEffect {
    Upgrade,
    Send(CallAttempt),
    Receive,
    RetireSocket,
    Finish(Result<PersonReply, PersonLinkError>),
}

pub(crate) struct ConnectionMachine;

impl ConnectionMachine {
    pub(crate) fn begin(call: AddressedPersonCall) -> (ConnectionState, ConnectionEffect) {
        (ConnectionState::Connecting(call), ConnectionEffect::Upgrade)
    }
}

impl StateTag for ConnectionState {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Connecting(_) => "connecting",
            Self::Connected(None) => "connectedIdle",
            Self::Connected(Some(_)) => "connectedAwaitingReply",
            Self::ClosedByLifetime(_) => "closedByLifetime",
            Self::Reconnecting(_) => "reconnecting",
            Self::Refused(_) => "refused",
        }
    }

    fn is_terminal(&self) -> bool {
        matches!(self, Self::Refused(_))
    }
}

impl EventTag for ConnectionEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Call(_) => "call",
            Self::Upgraded(_) => "upgraded",
            Self::LifetimeClosed => "lifetimeClosed",
            Self::SocketRetired => "socketRetired",
            Self::Reply { .. } => "reply",
            Self::Failed(_) => "failed",
        }
    }
}

#[derive(Debug)]
pub(crate) enum ConnectionRefusal {
    AlreadyRefused(PersonLinkError),
}

impl RefusalTag for ConnectionRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::AlreadyRefused(_) => "alreadyRefused",
        }
    }
}

impl StateMachine for ConnectionMachine {
    type State = ConnectionState;
    type Event = ConnectionEvent;
    type Effect = ConnectionEffect;
    type Error = ConnectionRefusal;

    fn transition(state: &ConnectionState, event: ConnectionEvent) -> StateMachineResult<Self> {
        use ConnectionEffect as Effect;
        use ConnectionEvent as Event;
        use ConnectionState as State;

        let (next, effect) = match (state, event) {
            (State::Connecting(call) | State::Reconnecting(call), Event::Upgraded(correlation)) => {
                let attempt = CallAttempt {
                    call: call.clone(),
                    correlation,
                };
                (
                    State::Connected(Some(attempt.clone())),
                    Effect::Send(attempt),
                )
            }
            (State::Connected(None), Event::Call(attempt)) => (
                State::Connected(Some(attempt.clone())),
                Effect::Send(attempt),
            ),
            (State::Connected(Some(attempt)), Event::LifetimeClosed) => (
                State::ClosedByLifetime(attempt.call.clone()),
                Effect::RetireSocket,
            ),
            (State::ClosedByLifetime(call), Event::SocketRetired) => {
                (State::Reconnecting(call.clone()), Effect::Upgrade)
            }
            (
                State::Connected(Some(attempt)),
                Event::Reply {
                    correlation,
                    result,
                },
            ) => {
                if correlation != attempt.correlation {
                    return Err(TransitionError::Stale);
                }
                let answer = match *result {
                    TypedCallResult::Answered { reply } => {
                        attempt.call.body.answer(&attempt.call.target, reply)
                    }
                    TypedCallResult::Refused { reason } => {
                        Err(PersonLinkError::CallRefused(reason))
                    }
                };
                if matches!(answer, Err(PersonLinkError::Protocol)) {
                    (
                        State::Refused(PersonLinkError::Protocol),
                        Effect::Finish(answer),
                    )
                } else {
                    (State::Connected(None), Effect::Finish(answer))
                }
            }
            (
                State::Connecting(_) | State::Connected(Some(_)) | State::Reconnecting(_),
                Event::Failed(error),
            ) => (State::Refused(error.clone()), Effect::Finish(Err(error))),
            (State::Refused(error), Event::Call(_)) => {
                return Err(TransitionError::Domain(ConnectionRefusal::AlreadyRefused(
                    error.clone(),
                )));
            }
            (
                State::Connecting(_)
                | State::Connected(Some(_))
                | State::ClosedByLifetime(_)
                | State::Reconnecting(_),
                event @ Event::Call(_),
            )
            | (
                State::Connected(_) | State::ClosedByLifetime(_) | State::Refused(_),
                event @ Event::Upgraded(_),
            )
            | (
                State::Connecting(_)
                | State::Connected(None)
                | State::ClosedByLifetime(_)
                | State::Reconnecting(_)
                | State::Refused(_),
                event @ Event::LifetimeClosed,
            )
            | (
                State::Connecting(_)
                | State::Connected(_)
                | State::Reconnecting(_)
                | State::Refused(_),
                event @ Event::SocketRetired,
            )
            | (
                State::Connecting(_)
                | State::Connected(None)
                | State::ClosedByLifetime(_)
                | State::Reconnecting(_)
                | State::Refused(_),
                event @ Event::Reply { .. },
            )
            | (
                State::Connected(None) | State::ClosedByLifetime(_) | State::Refused(_),
                event @ Event::Failed(_),
            ) => {
                return Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                });
            }
        };
        Ok((next, vec![effect]))
    }

    fn transitions() -> &'static [Transition] {
        const fn edge(from: &'static str, event: &'static str, to: &'static str) -> Transition {
            Transition {
                from,
                event,
                to,
                terminal: false,
            }
        }
        const fn refusal(from: &'static str, event: &'static str) -> Transition {
            Transition {
                from,
                event,
                to: "refused",
                terminal: true,
            }
        }
        const TRANSITIONS: &[Transition] = &[
            edge("connecting", "upgraded", "connectedAwaitingReply"),
            refusal("connecting", "failed"),
            edge("connectedIdle", "call", "connectedAwaitingReply"),
            edge("connectedAwaitingReply", "reply", "connectedIdle"),
            refusal("connectedAwaitingReply", "reply"),
            edge(
                "connectedAwaitingReply",
                "lifetimeClosed",
                "closedByLifetime",
            ),
            refusal("connectedAwaitingReply", "failed"),
            edge("closedByLifetime", "socketRetired", "reconnecting"),
            edge("reconnecting", "upgraded", "connectedAwaitingReply"),
            refusal("reconnecting", "failed"),
        ];
        TRANSITIONS
    }
}

#[cfg(test)]
#[path = "connection_machine_test.rs"]
mod tests;
