use approval_request_protocol::{
    Answer, ApprovalDecideReply, ApprovalListFilter, ApprovalListReply, ApprovalReadReply,
    ApprovalRequestId,
};
use central_link_protocol::{
    CentralCallReply, LinkCallRefusal,
    owner_decision_rpc::{OwnerDecisionReply, OwnerDecisionRequest, RecordOwnerDecisionRpc},
    person_link_rpc::{
        CreateOrganizationWorkspace, CreateOrganizationWorkspaceRefusal,
        CreateOrganizationWorkspaceResult, CreateOrganizationWorkspaceRpc, ListPersonSessions,
        ListPersonSessionsRpc, MachineAllowanceState, OrganizationMachinePage,
        OrganizationMachineStateFilter, OrganizationWorkspacePage, PersonMachinePageLimit,
        PersonSessionPage, PersonSessionPageLimit, PersonWorkspacePageLimit,
        SetMachineWorkspaceAllowanceRefusal, SetMachineWorkspaceAllowanceResult,
        WorkspaceBotOperation, WorkspaceBotResult, WorkspaceBotRpc,
        WorkspaceCollaborationOperation, WorkspaceCollaborationResult, WorkspaceCollaborationRpc,
        WorkspaceCreateDescription, WorkspaceCreateName, WorkspaceMembershipRefusal,
        WorkspaceMembershipReply, WorkspaceMembershipRequest, WorkspaceMembershipRpc,
    },
    session_create_rpc::{CreateRemoteSessionRefusal, CreateRemoteSessionReply, CreateSessionRpc},
};
use hegel::generators as gs;
use state_machine_core::{
    TransitionCheckError, check_declared_transitions, check_state_machine_transitions,
};

use super::{
    AddressedPersonCall, CallAttempt, ConnectionEffect as Effect, ConnectionEvent as Event,
    ConnectionMachine as Machine, ConnectionState as State, CorrelationId, DecidePersonApproval,
    DecidePersonApprovalRpc, Envelope, ListOrganizationMachines, ListOrganizationMachinesRpc,
    ListOrganizationWorkspaces, ListOrganizationWorkspacesRpc, ListPersonApprovals,
    ListPersonApprovalsRpc, OrganizationId, PersonCall, PersonLinkError, ReadPersonApproval,
    ReadPersonApprovalRpc, SetMachineWorkspaceAllowance, SetMachineWorkspaceAllowanceRpc,
    StateMachine, TransitionError, TypedCallResult,
};
use central_link_protocol::CentralLinkRpc;

fn organization() -> OrganizationId {
    "019f0000-0000-7000-8000-00000000c801"
        .to_owned()
        .try_into()
        .unwrap()
}

fn correlation(serial: u16) -> CorrelationId {
    format!("019f0000-0000-7000-8000-{serial:012x}")
        .parse()
        .unwrap()
}

#[path = "person/person_management_replies.rs"]
mod management;

fn person_calls() -> [PersonCall; 23] {
    let target = super::PersonSessionTarget {
        workspace_id: "019f0000-0000-7000-8000-00000000c819".parse().unwrap(),
        address: workspace_ids::SessionRef {
            machine_id: "019f0000-0000-7000-8000-00000000c818".parse().unwrap(),
            session_id: "session".parse().unwrap(),
        },
        central_session_id: "019f0000-0000-7000-8000-00000000c81c".parse().unwrap(),
        attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
    };
    let request_id: ApprovalRequestId = "019f0000-0000-7000-8000-00000000c813".parse().unwrap();
    [
        PersonCall::DeleteWorkLogText(super::PersonDeleteWorkLogText {
            workspace_id: target.workspace_id.clone(),
            entry_id: "019f0000-0000-7000-8000-00000000c820".parse().unwrap(),
            confirm_permanent_delete: true,
        }),
        PersonCall::ListSchedules(super::PersonListSchedules {
            limit: Default::default(),
            after_schedule_id: None,
        }),
        PersonCall::DisableSchedule(management::schedule()),
        PersonCall::EnableSchedule(management::schedule()),
        PersonCall::ListRetiredWakes(super::PersonListRetiredWakes {
            limit: Default::default(),
            after_delivery_id: None,
        }),
        PersonCall::RetryWakeDelivery(management::wake()),
        PersonCall::DiscardWakeDelivery(management::wake()),
        PersonCall::ListWorkspaces(ListOrganizationWorkspaces {
            operation_id: "019f0000-0000-7000-8000-00000000c811".parse().unwrap(),
            after: Some("019f0000-0000-7000-8000-00000000c812".parse().unwrap()),
            limit: PersonWorkspacePageLimit::try_from(1).unwrap(),
        }),
        PersonCall::CreateWorkspace(CreateOrganizationWorkspace {
            operation_id: "019f0000-0000-7000-8000-00000000c815".parse().unwrap(),
            name: WorkspaceCreateName::try_from("Fixture workspace".to_owned()).unwrap(),
            description: WorkspaceCreateDescription::try_from("Fixture description".to_owned())
                .unwrap(),
        }),
        PersonCall::ListApprovals(ListPersonApprovals {
            limit: Default::default(),
            filter: ApprovalListFilter::Waiting,
            cursor: None,
            session_id: None,
        }),
        PersonCall::ReadApproval(ReadPersonApproval {
            request_id: request_id.clone(),
        }),
        PersonCall::DecideApproval(DecidePersonApproval {
            request_id,
            operation_id: "019f0000-0000-7000-8000-00000000c814".parse().unwrap(),
            answer: Answer::Approval {
                option_id: approval_request_protocol::OfferedOptionId::new(1).unwrap(),
            },
        }),
        PersonCall::EngineRepair(super::OrganizationEngineRepairRequest::Retry {
            attempt_id: "019f0000-0000-7000-8000-00000000c81c".parse().unwrap(),
            operation_id: "019f0000-0000-7000-8000-00000000c81d".parse().unwrap(),
        }),
        PersonCall::RevokeMachine(super::RevokeOrganizationMachineEnrollment {
            enrollment_id: "019f0000-0000-7000-8000-00000000c81e"
                .to_owned()
                .try_into()
                .unwrap(),
            operation_id: "019f0000-0000-7000-8000-00000000c81f".parse().unwrap(),
        }),
        PersonCall::ListMachines(ListOrganizationMachines {
            operation_id: "019f0000-0000-7000-8000-00000000c816".parse().unwrap(),
            after: None,
            limit: PersonMachinePageLimit::default(),
            state_filter: OrganizationMachineStateFilter::All,
        }),
        PersonCall::SetMachineWorkspaceAllowance(SetMachineWorkspaceAllowance {
            operation_id: "019f0000-0000-7000-8000-00000000c817".parse().unwrap(),
            machine_id: "019f0000-0000-7000-8000-00000000c818".parse().unwrap(),
            workspace_id: "019f0000-0000-7000-8000-00000000c819".parse().unwrap(),
            state: MachineAllowanceState::Active,
        }),
        PersonCall::CloseSession(target.clone()),
        PersonCall::ReopenSession(target),
        PersonCall::ListSessions(ListPersonSessions {
            include_extended_metadata: true,
            title_contains: None,
            after: None,
            limit: PersonSessionPageLimit::default(),
        }),
        PersonCall::WorkspaceCollaboration(WorkspaceCollaborationOperation::List {
            workspace_id: "019f0000-0000-7000-8000-00000000c819".parse().unwrap(),
            state: None,
            limit: Default::default(),
            after_collaboration_id: None,
        }),
        PersonCall::OwnerDecision(OwnerDecisionRequest::Record {
            entry_id: "019f0000-0000-7000-8000-00000000c81a".parse().unwrap(),
        }),
        PersonCall::WorkspaceBot(WorkspaceBotOperation::ListBots {
            workspace_id: None,
            state: None,
            limit: Default::default(),
            after_bot_id: None,
        }),
        PersonCall::WorkspaceMembership(WorkspaceMembershipRequest::LeaveWorkspace {
            operation_id: "019f0000-0000-7000-8000-00000000c81b".parse().unwrap(),
            workspace_id: "019f0000-0000-7000-8000-00000000c819".parse().unwrap(),
        }),
    ]
}

fn person_call(body: PersonCall) -> AddressedPersonCall {
    Envelope {
        target: organization(),
        body,
    }
}

fn reply(call: &PersonCall, serial: u16, target: OrganizationId) -> Event {
    let reply: CentralCallReply = match call {
        PersonCall::DeleteWorkLogText(request) => {
            super::PersonDeleteWorkLogTextRpc::reply(Envelope {
                target,
                body: super::PersonDeleteWorkLogTextReply::Deleted {
                    entry_id: request.entry_id.clone(),
                },
            })
        }
        PersonCall::ListSchedules(request) => super::PersonListSchedulesRpc::reply(Envelope {
            target,
            body: management::schedules(request),
        }),
        PersonCall::ManageSchedule(request) => super::PersonManageScheduleRpc::reply(Envelope {
            target,
            body: management::absent_schedule(&request.operation()),
        }),
        PersonCall::EnableSchedule(request) => super::PersonEnableScheduleRpc::reply(Envelope {
            target,
            body: management::absent_schedule(&request.enable()),
        }),
        PersonCall::DisableSchedule(request) => super::PersonDisableScheduleRpc::reply(Envelope {
            target,
            body: management::absent_schedule(&request.disable()),
        }),
        PersonCall::ListRetiredWakes(_) => super::PersonListRetiredWakesRpc::reply(Envelope {
            target,
            body: super::PersonRetiredWakesPage {
                deliveries: Vec::new(),
                next_after_delivery_id: None,
                unreadable_records: 0,
            },
        }),
        PersonCall::RetryWakeDelivery(request) => {
            super::PersonRetryWakeDeliveryRpc::reply(Envelope {
                target,
                body: management::retried(request),
            })
        }
        PersonCall::DiscardWakeDelivery(request) => {
            super::PersonDiscardWakeDeliveryRpc::reply(Envelope {
                target,
                body: management::discarded(request),
            })
        }
        PersonCall::ListWorkspaces(_) => ListOrganizationWorkspacesRpc::reply(Envelope {
            target,
            body: OrganizationWorkspacePage {
                workspaces: Vec::new(),
                next: None,
            },
        }),
        PersonCall::CreateWorkspace(_) => CreateOrganizationWorkspaceRpc::reply(Envelope {
            target,
            body: CreateOrganizationWorkspaceResult::Refused {
                reason: CreateOrganizationWorkspaceRefusal::NameInUse {},
            },
        }),
        PersonCall::ListApprovals(_) => ListPersonApprovalsRpc::reply(Envelope {
            target,
            body: ApprovalListReply::Page {
                items: Vec::new(),
                next: None,
            },
        }),
        PersonCall::ReadApproval(_) => ReadPersonApprovalRpc::reply(Envelope {
            target,
            body: Box::new(ApprovalReadReply::NotVisible {}),
        }),
        PersonCall::DecideApproval(_) => DecidePersonApprovalRpc::reply(Envelope {
            target,
            body: ApprovalDecideReply::TooLate {},
        }),
        PersonCall::EngineRepair(_) => super::EngineRepairRpc::reply(Envelope {
            target,
            body: super::OrganizationEngineRepairReply::Retried {},
        }),
        PersonCall::RevokeMachine(_) => {
            super::RevokeOrganizationMachineEnrollmentRpc::reply(Envelope {
                target,
                body: super::RevokeOrganizationMachineEnrollmentResult::Revoked {},
            })
        }
        PersonCall::ListMachines(_) => ListOrganizationMachinesRpc::reply(Envelope {
            target,
            body: OrganizationMachinePage {
                machines: Vec::new(),
                next: None,
            },
        }),
        PersonCall::SetMachineWorkspaceAllowance(_) => {
            SetMachineWorkspaceAllowanceRpc::reply(Envelope {
                target,
                body: SetMachineWorkspaceAllowanceResult::Refused {
                    reason: SetMachineWorkspaceAllowanceRefusal::MachineNotFound {},
                },
            })
        }
        PersonCall::CloseSession(_) => super::PersonCloseSessionRpc::reply(Envelope {
            target,
            body: super::PersonSessionControlReply::Saved {
                target_notified: true,
            },
        }),
        PersonCall::ReopenSession(_) => super::PersonReopenSessionRpc::reply(Envelope {
            target,
            body: super::PersonSessionControlReply::Saved {
                target_notified: true,
            },
        }),
        PersonCall::ListSessions(_) => ListPersonSessionsRpc::reply(Envelope {
            target,
            body: PersonSessionPage {
                unreadable_records: None,
                sessions: Vec::new(),
                next: None,
            },
        }),
        PersonCall::WorkspaceCollaboration(_) => WorkspaceCollaborationRpc::reply(Envelope {
            target,
            body: Box::new(WorkspaceCollaborationResult::Conflict {}),
        }),
        PersonCall::OwnerDecision(request) => RecordOwnerDecisionRpc::reply(Envelope {
            target,
            body: OwnerDecisionReply::Recorded {
                entry_id: request.entry_id().clone(),
            },
        }),
        PersonCall::WorkspaceBot(_) => WorkspaceBotRpc::reply(Envelope {
            target,
            body: Box::new(WorkspaceBotResult::Conflict {}),
        }),
        PersonCall::WorkspaceMembership(_) => WorkspaceMembershipRpc::reply(Envelope {
            target,
            body: Box::new(WorkspaceMembershipReply::Refused {
                reason: WorkspaceMembershipRefusal::NotMember {},
            }),
        }),
        PersonCall::CreateSession(_) => CreateSessionRpc::reply(Envelope {
            target,
            body: CreateRemoteSessionReply::Refused {
                reason: CreateRemoteSessionRefusal::MachineOffline {},
            },
        }),
    };
    Event::Reply {
        correlation: correlation(serial),
        result: Box::new(TypedCallResult::Answered { reply }),
    }
}

#[test]
fn table_and_reducer_cover_each_other() {
    for call in person_calls().map(person_call) {
        check_call_transitions(call);
    }
}

fn check_call_transitions(call: AddressedPersonCall) {
    let attempt = CallAttempt {
        call: call.clone(),
        correlation: correlation(1),
    };
    let states = [
        State::Connecting(call.clone()),
        State::Connected(None),
        State::Connected(Some(attempt.clone())),
        State::ClosedByLifetime(call.clone()),
        State::Reconnecting(call.clone()),
        State::Refused(PersonLinkError::Socket),
    ];
    let events = [
        Event::Call(attempt),
        Event::Upgraded(correlation(2)),
        Event::LifetimeClosed,
        Event::SocketRetired,
        reply(&call.body, 1, organization()),
        reply(&call.body, 2, organization()),
        reply(
            &call.body,
            1,
            "019f0000-0000-7000-8000-00000000c899"
                .to_owned()
                .try_into()
                .unwrap(),
        ),
        Event::Failed(PersonLinkError::Upgrade),
    ];
    let cases = || {
        states.iter().flat_map(|state| {
            events
                .iter()
                .map(move |event| (state.clone(), event.clone()))
        })
    };
    check_state_machine_transitions::<Machine>(cases()).unwrap();

    let mut missing = Machine::transitions().to_vec();
    missing.pop().unwrap();
    let apply = |state: &State, event| Machine::transition(state, event).ok().map(|(next, _)| next);
    assert!(matches!(
        check_declared_transitions(cases(), &missing, apply),
        Err(TransitionCheckError::Undeclared(_))
    ));

    let mut extra = Machine::transitions().to_vec();
    let unwitnessed = state_machine_core::Transition {
        from: "refused",
        event: "lifetimeClosed",
        to: "reconnecting",
        terminal: false,
    };
    extra.push(unwitnessed);
    assert_eq!(
        check_declared_transitions(cases(), &extra, apply),
        Err(TransitionCheckError::Unreachable(unwitnessed))
    );
}

#[hegel::test(test_cases = 48)]
fn generated_histories_keep_one_call_and_ignore_old_replies(case: hegel::TestCase) {
    let lifetimes = case.draw(gs::integers::<u16>().min_value(1).max_value(8));
    let repetitions = case.draw(gs::integers::<u8>().min_value(1).max_value(5));
    let refuse_at_end = case.draw(gs::booleans());
    for call in person_calls().map(person_call) {
        check_call_history(call, lifetimes, repetitions, refuse_at_end);
    }
}

fn check_call_history(
    call: AddressedPersonCall,
    lifetimes: u16,
    repetitions: u8,
    refuse_at_end: bool,
) {
    let (mut state, initial) = Machine::begin(call.clone());
    assert!(matches!(initial, Effect::Upgrade));
    for serial in 1..=lifetimes {
        let (connected, effects) =
            Machine::transition(&state, Event::Upgraded(correlation(serial))).unwrap();
        assert!(matches!(effects.as_slice(), [Effect::Send(attempt)]
            if attempt.correlation == correlation(serial) && attempt.call == call));
        for _ in 0..repetitions {
            assert!(matches!(
                Machine::transition(&connected, reply(&call.body, serial - 1, organization())),
                Err(TransitionError::Stale)
            ));
        }
        let (closed, effects) = Machine::transition(&connected, Event::LifetimeClosed).unwrap();
        assert!(matches!(effects.as_slice(), [Effect::RetireSocket]));
        let (reconnecting, effects) = Machine::transition(&closed, Event::SocketRetired).unwrap();
        assert!(matches!(effects.as_slice(), [Effect::Upgrade]));
        state = reconnecting;
    }

    let serial = lifetimes + 1;
    let (connected, effects) =
        Machine::transition(&state, Event::Upgraded(correlation(serial))).unwrap();
    assert!(matches!(effects.as_slice(), [Effect::Send(attempt)] if attempt.call == call));
    let answer = if refuse_at_end {
        Event::Reply {
            correlation: correlation(serial),
            result: Box::new(TypedCallResult::Refused {
                reason: LinkCallRefusal::WrongTarget,
            }),
        }
    } else {
        reply(&call.body, serial, organization())
    };
    let (idle, effects) = Machine::transition(&connected, answer.clone()).unwrap();
    if refuse_at_end {
        assert!(matches!(
            effects.as_slice(),
            [Effect::Finish(Err(PersonLinkError::CallRefused(
                LinkCallRefusal::WrongTarget
            )))]
        ));
    } else {
        assert!(matches!(effects.as_slice(), [Effect::Finish(Ok(_))]));
    }
    assert!(matches!(idle, State::Connected(None)));
    assert!(matches!(
        Machine::transition(&idle, answer),
        Err(TransitionError::NotAllowed { .. })
    ));
}

#[test]
fn decide_rejects_a_correlated_reply_of_another_call_type() {
    let [
        work_log_delete,
        schedules,
        schedule_disable,
        schedule_enable,
        retired_wakes,
        wake_retry,
        wake_discard,
        workspace_list,
        workspace_create,
        approval_list,
        approval_read,
        decide,
        engine_repair,
        machine_revocation,
        machine_list,
        machine_allowance,
        session_close,
        session_reopen,
        session_list,
        workspace_collaboration,
        owner_decision,
        workspace_bot,
        workspace_membership,
    ] = person_calls();
    let state = State::Connected(Some(CallAttempt {
        call: person_call(decide),
        correlation: correlation(1),
    }));

    for call in [
        work_log_delete,
        schedules,
        schedule_disable,
        schedule_enable,
        retired_wakes,
        wake_retry,
        wake_discard,
        workspace_list,
        workspace_create,
        approval_list,
        approval_read,
        engine_repair,
        machine_revocation,
        machine_list,
        machine_allowance,
        session_close,
        session_reopen,
        session_list,
        workspace_collaboration,
        owner_decision,
        workspace_bot,
        workspace_membership,
    ] {
        let (next, effects) = Machine::transition(&state, reply(&call, 1, organization())).unwrap();

        assert!(matches!(next, State::Refused(PersonLinkError::Protocol)));
        assert!(matches!(
            effects.as_slice(),
            [Effect::Finish(Err(PersonLinkError::Protocol))]
        ));
    }
}

#[test]
fn deletion_receipt_must_match_the_confirmed_entry() {
    let request = super::PersonDeleteWorkLogText {
        workspace_id: "019f0000-0000-7000-8000-00000000c819".parse().unwrap(),
        entry_id: "019f0000-0000-7000-8000-00000000c820".parse().unwrap(),
        confirm_permanent_delete: true,
    };
    let confirmed = PersonCall::DeleteWorkLogText(request.clone());
    let accepted = |call: &PersonCall, entry_id| {
        call.answer(
            &organization(),
            super::PersonDeleteWorkLogTextRpc::reply(Envelope {
                target: organization(),
                body: super::PersonDeleteWorkLogTextReply::Deleted { entry_id },
            }),
        )
    };
    assert!(accepted(&confirmed, request.entry_id.clone()).is_ok());
    let wrong = "019f0000-0000-7000-8000-00000000c821".parse().unwrap();
    assert!(matches!(
        accepted(&confirmed, wrong),
        Err(PersonLinkError::Protocol)
    ));
    let id = request.entry_id.clone();
    let unconfirmed = PersonCall::DeleteWorkLogText(super::PersonDeleteWorkLogText {
        confirm_permanent_delete: false,
        ..request
    });
    assert!(matches!(
        accepted(&unconfirmed, id),
        Err(PersonLinkError::Protocol)
    ));
}

#[test]
fn delivery_receipt_is_bound_to_the_named_delivery_even_when_the_operation_matches() {
    let request = management::wake();
    let retry = PersonCall::RetryWakeDelivery(request.clone());
    let mut answer = management::retried(&request);
    let workspace_model::s4a_wake_wire::WakeResult::Answered(
        workspace_model::s4a_wake_wire::WakeAnswer::DeliveryRetryScheduled { delivery_id, .. },
    ) = &mut answer.result
    else {
        panic!("expected retry")
    };
    *delivery_id = "019f0000-0000-7000-8000-00000000c822"
        .to_owned()
        .try_into()
        .unwrap();
    assert!(matches!(
        retry.answer(
            &organization(),
            super::PersonRetryWakeDeliveryRpc::reply(Envelope {
                target: organization(),
                body: answer
            })
        ),
        Err(PersonLinkError::Protocol)
    ));
}
