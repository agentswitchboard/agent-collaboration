//! `approvals/DEL-15` V14 (R51, R52) observed on the wire of Mac A's one shared link. Mac A
//! dials real Tokio Central through a frame tap, so each case reads the exact `CallMac`
//! correlations Central sent and the exact reply Mac A's real writer put on the socket.
//!
//! Eight notices stalled in front of the real Host port fill the notice cap; the ninth is
//! answered `centralFault` under its own correlation, on the same physical connection, before
//! any of the eight. Meanwhile every other call kind still completes over that socket: an
//! owner's `CreateSession`, Central's `DeliverEnding` for a request Mac A holds, and a
//! schedule's `StartScheduleRun`. And inversely, while a create occupies a call slot, eight
//! notices are still admitted and the ninth is still refused the same way. Mac A never redials and
//! registers its run once. Every wait is on the wire or a count, never on time.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "Joined E2E case helpers fail immediately on a broken fixture precondition."
)]

use std::time::Duration;

use approval_request_protocol::{
    Answer, ApprovalDecideReply, OfferedOptionId, RaiseReply, RouterRunId,
};
use central_link_protocol::{
    CorrelationId, LinkCallRefusal, MacCallKind, MacCallReply, TypedCallResult,
    approval_rpc::{
        ApprovalHolderTarget, ApprovalNoticeReply, ApprovalServiceTarget, RaiseApprovalRpc,
    },
    session_create_rpc::CreateRemoteSessionReply,
};
use central_person_link_client::approvals::ApprovalDecisionOutcome;
use collaboration_central_conformance::approval_provider_scenarios::{ProviderAsk, provider_raise};
use collaboration_protocol::SessionRef;
use router_clock::RuntimeClock as _;
use runtime_primitives::SyncTime;
use switchboard_coordination_ports::schedule_tools::{
    AdmittedLocalSession, ScheduleAnswer, ScheduleCoordinationPort as _, ScheduleCreateArguments,
    ScheduleEnd, ThreadOwnership, TimingRule,
};
use switchboard_message_system::{
    CentralWorkOutcome,
    approval_notice_driver::{ApprovalNoticeDelivery, ApprovalRequestId},
    schedule_tool_port::ScheduleCoordinator,
    wake_tool_port::LocalSessionProofProvider,
};
use workspace_ids::ApprovalRequestId as CentralApprovalRequestId;
use workspace_ids::CentralSessionId;

use super::fixture::{TwoMacRemoteCreateStack, WireLog};
use super::parent_approval_support::{ChildHolder, parent_proof};

const PARENT_OPERATION: &str = "019a0000-0000-7000-8000-00000000d1b1";
const CREATE_OPERATIONS: [&str; 2] = [
    "019a0000-0000-7000-8000-00000000d1b2",
    "019a0000-0000-7000-8000-00000000d1b3",
];
const SCHEDULE_OPERATION: &str = "019a0000-0000-7000-8000-00000000d1b4";
const DECISION_OPERATION: &str = "019a0000-0000-7000-8000-00000000d1b5";
const OWNER_HUMAN_ID: &str = "mac-a-real-owner";
/// The oracle's own notice cap (`approvals/R51`), not the production constant.
const NOTICE_CAP: usize = 8;
/// Mac A's own provider approval; the delegate's are numbered from 1.
const OWN_REQUEST_ORDINAL: u16 = 0x0a1;
/// Central's schedule grid.
const GRID_SECONDS: i64 = 300;

/// A live parent on Mac A with a delegate whose holder raises to it.
struct LiveParent {
    stack: TwoMacRemoteCreateStack,
    parent: SessionRef,
    parent_central: CentralSessionId,
    holder: ChildHolder,
    child: CentralSessionId,
}

impl LiveParent {
    async fn start() -> Self {
        let stack = TwoMacRemoteCreateStack::start().await;
        let (parent, parent_central, _) = stack
            .mac_a
            .start_operator_session(
                PARENT_OPERATION,
                stack.workspace_a.clone(),
                stack.mac_a.root.path(),
            )
            .await;
        let proof = parent_proof(&stack, &parent).await;
        let mut holder = ChildHolder::open(&stack).await;
        let child = holder.delegate_of(&stack, &proof.central_session_id).await;
        // Mac A executes an owner's create only once it knows its owner, as Mac B does.
        stack.mac_a.supervisor.set_owner_human_id_for_test(
            message_board::HumanId::try_from(OWNER_HUMAN_ID.to_owned()).unwrap(),
        );
        Self {
            stack,
            parent,
            parent_central,
            holder,
            child,
        }
    }
}

/// Stalls `NOTICE_CAP` of `child`'s notices at Mac A's Host port, raises one more, and answers
/// the correlations of the stalled ones and of the ninth, once the ninth is answered.
async fn stall_the_cap_and_refuse_the_ninth(
    stack: &TwoMacRemoteCreateStack,
    holder: &mut ChildHolder,
    child: &CentralSessionId,
) -> (Vec<CorrelationId>, CorrelationId) {
    stall_the_cap(stack, holder, child).await;
    refuse_the_ninth(stack, holder, child).await
}

/// Stalls `NOTICE_CAP` of `child`'s notices at Mac A's Host port.
async fn stall_the_cap(
    stack: &TwoMacRemoteCreateStack,
    holder: &mut ChildHolder,
    child: &CentralSessionId,
) {
    let hold = &stack.mac_a.notice_hold;
    hold.close();
    for ordinal in 1..=NOTICE_CAP {
        holder.raise(child, u16::try_from(ordinal).unwrap()).await;
        hold.until_arrived(ordinal).await;
    }
}

/// With the cap stalled, raises one more of `child`'s notices; answers the correlations of
/// the stalled ones and of the ninth, once the ninth is answered on the wire.
async fn refuse_the_ninth(
    stack: &TwoMacRemoteCreateStack,
    holder: &mut ChildHolder,
    child: &CentralSessionId,
) -> (Vec<CorrelationId>, CorrelationId) {
    holder
        .raise(child, u16::try_from(NOTICE_CAP + 1).unwrap())
        .await;
    let wire = stack
        .mac_a
        .wire
        .until(|log| {
            log.mac_calls(MacCallKind::ApprovalNotice)
                .get(NOTICE_CAP)
                .is_some_and(|ninth| log.mac_reply(ninth).is_some())
        })
        .await;
    let mut notices = wire.mac_calls(MacCallKind::ApprovalNotice);
    assert_eq!(notices.len(), NOTICE_CAP + 1, "{notices:?}");
    let ninth = notices.pop().unwrap();
    (notices, ninth)
}

/// The ninth notice's exact wire answer, and none for the stalled eight.
fn assert_ninth_refused_alone(wire: &WireLog, stalled: &[CorrelationId], ninth: &CorrelationId) {
    assert_eq!(
        wire.mac_reply(ninth),
        Some(TypedCallResult::Refused {
            reason: LinkCallRefusal::CentralFault
        })
    );
    for correlation in stalled {
        assert_eq!(wire.mac_reply(correlation), None, "{correlation:?}");
    }
}

/// Each released notice settled on the wire exactly as the real Host port answered its
/// request (`answers`, from the notice hold): `received` and `notHere` as answers, a failed
/// forward as `centralFault`.
pub(super) fn assert_settled_as_the_host_answered(
    answers: &[(ApprovalRequestId, ApprovalNoticeDelivery)],
    wire: &WireLog,
    released: &[CorrelationId],
) {
    for call in released {
        let request = wire.notice_request(call).unwrap();
        let (_, delivered) = answers
            .iter()
            .find(|(answered, _)| answered.as_str() == request.as_str())
            .unwrap_or_else(|| panic!("{call:?}: the Host never answered {request}"));
        let reply = wire.mac_reply(call);
        let settled = match (delivered, &reply) {
            (
                ApprovalNoticeDelivery::Received,
                Some(TypedCallResult::Answered {
                    reply: MacCallReply::ApprovalNotice(envelope),
                }),
            ) => matches!(envelope.body, ApprovalNoticeReply::Received {}),
            (
                ApprovalNoticeDelivery::NotHere,
                Some(TypedCallResult::Answered {
                    reply: MacCallReply::ApprovalNotice(envelope),
                }),
            ) => matches!(envelope.body, ApprovalNoticeReply::NotHere {}),
            (
                ApprovalNoticeDelivery::Failed,
                Some(TypedCallResult::Refused {
                    reason: LinkCallRefusal::CentralFault,
                }),
            ) => true,
            _ => false,
        };
        assert!(
            settled,
            "{call:?}: the Host answered {delivered:?}, the wire carried {reply:?}"
        );
        assert_eq!(wire.mac_replies(call).len(), 1, "{call:?}");
    }
}

/// One physical connection and one run registration, the whole case long.
fn assert_one_connection(wire: &WireLog) {
    assert_eq!(wire.connections(), 1);
    assert_eq!(wire.registrations(), 1);
}

/// Waits for the reply to the first `CallMac` of `kind` and requires it answered.
async fn answered_on_the_wire(stack: &TwoMacRemoteCreateStack, kind: MacCallKind) -> MacCallReply {
    let wire = stack
        .mac_a
        .wire
        .until(|log| {
            log.mac_calls(kind)
                .first()
                .is_some_and(|call| log.mac_reply(call).is_some())
        })
        .await;
    let call = wire.mac_calls(kind).remove(0);
    match wire.mac_reply(&call) {
        Some(TypedCallResult::Answered { reply }) => reply,
        other => panic!("{kind:?} was not answered on the wire: {other:?}"),
    }
}

/// Mac A raises its own provider approval on its link, as its custody would; the requesting
/// session is an ordinary one, so the owner decides it and Central owes Mac A the ending.
async fn raise_on_mac_a(
    stack: &TwoMacRemoteCreateStack,
    session: &CentralSessionId,
) -> CentralApprovalRequestId {
    let calls = stack.mac_a.mac.system.central_calls();
    let enrollment = calls.registered_link().unwrap().enrollment().clone();
    let router_run: RouterRunId = loop {
        if let Some(run) = stack.mac_a.kinds.approval_link.current_router_run() {
            break run;
        }
        tokio::task::yield_now().await;
    };
    let target = ApprovalHolderTarget {
        organization_id: enrollment.organization_id.clone(),
        machine_id: enrollment.machine_id.clone(),
        enrollment_id: enrollment.enrollment_id.clone(),
        router_run,
    };
    let raise =
        provider_raise(&target, session, OWN_REQUEST_ORDINAL, ProviderAsk::Approval).unwrap();
    let request_id = raise.request_id().clone();
    let reply = calls
        .call::<RaiseApprovalRpc>(
            ApprovalServiceTarget {
                organization_id: enrollment.organization_id,
            },
            raise,
            stack.clock.monotonic_now().after(Duration::from_secs(30)),
        )
        .await;
    assert!(
        matches!(
            reply,
            CentralWorkOutcome::Answered(RaiseReply::Receipt { .. })
        ),
        "Mac A's own raise was not received"
    );
    request_id
}

/// A schedule that starts `parent` once, at the next grid mark, made over Mac A's link.
async fn schedule_parent_at_next_mark(
    stack: &TwoMacRemoteCreateStack,
    parent: &SessionRef,
) -> chrono::DateTime<chrono::Utc> {
    let now = stack.clock.utc_now().timestamp();
    let mark =
        chrono::DateTime::from_timestamp((now.div_euclid(GRID_SECONDS) + 1) * GRID_SECONDS, 0)
            .unwrap();
    let caller =
        AdmittedLocalSession::admitted_by_local_session_directory(workspace_ids::SessionRef {
            machine_id: stack.mac_a.machine_id.clone(),
            session_id: String::from(parent.session_id.clone()).parse().unwrap(),
        });
    let arguments = ScheduleCreateArguments {
        caller_session_id: None,
        operation_id: Some(serde_json::from_value(serde_json::json!(SCHEDULE_OPERATION)).unwrap()),
        target: workspace_ids::SessionRef {
            machine_id: stack.mac_a.machine_id.clone(),
            session_id: String::from(parent.session_id.clone()).parse().unwrap(),
        },
        thread_ownership: ThreadOwnership::ExistingSession,
        timing: TimingRule::At { at: mark },
        ends_at: ScheduleEnd::None {},
        instruction: "Check the build.".to_owned().try_into().unwrap(),
        run_timeout_seconds: None,
    };
    let coordinator = ScheduleCoordinator::new(
        stack.mac_a.mac.system.central_calls(),
        std::sync::Arc::clone(&stack.mac_a.proof_lookups)
            as std::sync::Arc<dyn LocalSessionProofProvider>,
        stack.clock.clone(),
    );
    let made = coordinator
        .run(
            &caller,
            arguments.into_operation(|| panic!("the case names its id")),
        )
        .await;
    assert!(
        matches!(made, Ok(ScheduleAnswer::Created { .. })),
        "the schedule was not created: {made:?}"
    );
    mark
}

/// The time Central's next alarm is published for.
async fn published_alarm(stack: &TwoMacRemoteCreateStack) -> chrono::DateTime<chrono::Utc> {
    stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap()
        .runtime()
        .statement_host()
        .published_alarm()
        .unwrap()
        .unwrap()
}

/// Fires Central's due alarm at `mark`, with the one clock moved to exactly the mark.
async fn fire_alarm_at(stack: &TwoMacRemoteCreateStack, mark: chrono::DateTime<chrono::Utc>) {
    let owner = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap();
    let runtime = owner.runtime();
    assert_eq!(
        runtime.statement_host().published_alarm().unwrap(),
        Some(mark)
    );
    let completed = runtime.alarm_completion_count();
    let mut alarm = stack.central.hold_next_alarm().await.unwrap();
    stack
        .clock
        .advance_to(SyncTime::from_unix_millis(mark.timestamp_millis()))
        .unwrap();
    alarm.until_held().await;
    alarm.release();
    runtime.until_alarm_completed(completed + 1).await;
}

#[tokio::test]
async fn the_ninth_notice_is_refused_on_the_wire_while_every_other_kind_completes_on_one_socket() {
    // Arrange: a live parent with a delegate, a schedule for the parent due at the next mark,
    // and a request Mac A itself holds. Mac A has one connection and one registration.
    let mut live = LiveParent::start().await;
    assert_one_connection(&live.stack.mac_a.wire.log());
    let mark = schedule_parent_at_next_mark(&live.stack, &live.parent).await;
    // Central's alarm for the mark may sit after it; the clock stops one second short.
    let due = published_alarm(&live.stack).await;
    assert!(
        due >= mark && due < mark + Duration::from_secs(300),
        "Central's next alarm {due} is not the schedule's mark {mark}"
    );
    live.stack
        .clock
        .advance_to(SyncTime::from_unix_millis(due.timestamp_millis() - 1_000))
        .unwrap();
    let own = raise_on_mac_a(&live.stack, &live.parent_central).await;

    // Act: eight notices stall at the Host port.
    stall_the_cap(&live.stack, &mut live.holder, &live.child).await;

    // Act / Assert (R52): the schedule's mark arrives; its start is admitted and answered
    // over the same socket while the eight stall.
    fire_alarm_at(&live.stack, due).await;
    assert!(matches!(
        answered_on_the_wire(&live.stack, MacCallKind::StartScheduleRun).await,
        MacCallReply::StartScheduleRun(_)
    ));
    let started = live.stack.mac_a.kinds.next_start().await.unwrap();
    assert_eq!(
        started.session_id.as_str(),
        String::from(live.parent.session_id.clone()).as_str()
    );

    // Act: a ninth notice arrives.
    let (stalled, ninth) = refuse_the_ninth(&live.stack, &mut live.holder, &live.child).await;

    // Assert (R51): the ninth alone is answered, `centralFault` under its own correlation.
    let stack = &live.stack;
    assert_ninth_refused_alone(&stack.mac_a.wire.log(), &stalled, &ninth);
    assert_eq!(stack.mac_a.notice_hold.arrived(), NOTICE_CAP);

    // Act / Assert (R52): an owner's create completes over the same socket.
    let created = stack
        .owner_create(TwoMacRemoteCreateStack::owner_request(
            CREATE_OPERATIONS[0],
            stack.mac_a.machine_id.clone(),
            Some(stack.workspace_a.clone()),
            stack.mac_a.root.path(),
            "acceptEdits",
            false,
        ))
        .await;
    assert!(
        matches!(created, CreateRemoteSessionReply::Created { .. }),
        "{created:?}"
    );
    assert!(matches!(
        answered_on_the_wire(stack, MacCallKind::CreateSession).await,
        MacCallReply::CreateSession(_)
    ));

    // Act / Assert: the owner decides Mac A's own request; its ending is answered.
    let decided = stack
        .signin
        .client()
        .decide_approval(
            own.clone(),
            DECISION_OPERATION.parse().unwrap(),
            Answer::Approval {
                option_id: OfferedOptionId::new(1).unwrap(),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        decided,
        ApprovalDecisionOutcome::Reply(ApprovalDecideReply::SavedDecision { .. })
    ));
    assert!(matches!(
        answered_on_the_wire(stack, MacCallKind::DeliverEnding).await,
        MacCallReply::DeliverEnding(_)
    ));

    // Assert: the eight still stall, unanswered, on the one connection.
    let wire = stack.mac_a.wire.log();
    assert_ninth_refused_alone(&wire, &stalled, &ninth);
    assert_one_connection(&wire);

    // Act: the stalled notices are let through.
    stack.mac_a.notice_hold.release();

    // Assert: each of the eight settles exactly once, as the Host answered it, on the same
    // connection.
    let wire = stack
        .mac_a
        .wire
        .until(|log| stalled.iter().all(|call| log.mac_reply(call).is_some()))
        .await;
    assert_settled_as_the_host_answered(&stack.mac_a.notice_hold.host_answers(), &wire, &stalled);
    assert_eq!(wire.mac_replies(&ninth).len(), 1);
    assert_one_connection(&wire);

    drop(live.holder);
    live.stack.close().await;
}

#[tokio::test]
async fn with_a_create_holding_a_call_slot_eight_notices_are_admitted_and_the_ninth_refused() {
    // Arrange: an owner's create for Mac A held in front of the real executor. (One person
    // client at a time: Central's sign-in refuses a second concurrent client's credential.)
    let LiveParent {
        stack,
        mut holder,
        child,
        ..
    } = LiveParent::start().await;
    let creates_held = &stack.mac_a.kinds.create_hold;
    creates_held.close();
    let request = TwoMacRemoteCreateStack::owner_request(
        CREATE_OPERATIONS[1],
        stack.mac_a.machine_id.clone(),
        Some(stack.workspace_a.clone()),
        stack.mac_a.root.path(),
        "acceptEdits",
        false,
    );
    let (stalled, ninth, creates_on_wire) = {
        let creates = stack.owner_create(request);
        tokio::pin!(creates);
        tokio::select! {
            biased;
            () = creates_held.until_arrived(1) => {}
            _ = &mut creates => panic!("a held create completed"),
        }
        let creates_on_wire = stack.mac_a.wire.log().mac_calls(MacCallKind::CreateSession);
        assert_eq!(creates_on_wire.len(), 1);

        // Act: while the create occupies a slot, eight notices stall and a ninth arrives.
        let (stalled, ninth) =
            stall_the_cap_and_refuse_the_ninth(&stack, &mut holder, &child).await;

        // Assert (R51): the eight were admitted; the ninth alone is refused, and no create
        // is answered yet.
        let wire = stack.mac_a.wire.log();
        assert_ninth_refused_alone(&wire, &stalled, &ninth);
        assert_eq!(stack.mac_a.notice_hold.arrived(), NOTICE_CAP);
        for create in &creates_on_wire {
            assert_eq!(wire.mac_reply(create), None);
        }

        // Act: the notices go first, then the creates.
        stack.mac_a.notice_hold.release();
        let wire = stack
            .mac_a
            .wire
            .until(|log| stalled.iter().all(|call| log.mac_reply(call).is_some()))
            .await;
        assert!(
            creates_on_wire
                .iter()
                .all(|create| wire.mac_reply(create).is_none())
        );
        creates_held.release();
        let created = creates.await;

        // Assert: the create completed.
        assert!(
            matches!(created, CreateRemoteSessionReply::Created { .. }),
            "{created:?}"
        );
        (stalled, ninth, creates_on_wire)
    };

    // Assert: every stalled notice settled as the Host answered it and the create was
    // answered, on one socket.
    let wire = stack.mac_a.wire.log();
    assert_eq!(wire.mac_replies(&ninth).len(), 1);
    assert_settled_as_the_host_answered(&stack.mac_a.notice_hold.host_answers(), &wire, &stalled);
    for create in &creates_on_wire {
        assert!(matches!(
            wire.mac_reply(create),
            Some(TypedCallResult::Answered {
                reply: MacCallReply::CreateSession(_)
            })
        ));
    }
    assert_one_connection(&wire);

    drop(holder);
    stack.close().await;
}
