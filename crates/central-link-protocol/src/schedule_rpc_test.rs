//! Tier 1: each schedule RPC accepts only the reply that answers its own request. A schedule
//! command's reply must echo its subject, answer its operation and, when it fails, repeat every
//! identity the request named, and a page only for the page asked for; a run start is handled
//! only by the Mac its session is on and answered only for its own run and try; a report is
//! acknowledged only for its own run, try and kind. A start always opens an unloaded session,
//! and every message refuses unknown fields.
use super::{
    ReportScheduleRunOutcome, ReportScheduleRunOutcomeRpc, ScheduleCommandRpc,
    ScheduleReplyMismatch, ScheduleRunOutcome, ScheduleRunReportKind, ScheduleRunReportReply,
    ScheduleRunReportResult, ScheduleRunTarget, StartDispatchRefusal, StartScheduleRun,
    StartScheduleRunReceipt, StartScheduleRunRpc, dispatch_start_schedule_run,
};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{CorrelatedDispatchError, CorrelatedRpc, Envelope, dispatch_correlated};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use workspace_model::s4b_schedule_wire::{
    ScheduleAnswer, ScheduleCommand, ScheduleCommandReply, ScheduleErrorClass, ScheduleErrorCode,
    ScheduleErrorStage, ScheduleNextAction, ScheduleOperationError, ScheduleResult,
};

const ORGANIZATION: &str = "019f0000-0000-7000-8000-0000000000a1";
const OTHER_ORGANIZATION: &str = "019f0000-0000-7000-8000-0000000000a2";
const OPERATION: &str = "019f0000-0000-7000-8000-000000000001";
const OTHER: &str = "019f0000-0000-7000-8000-000000000002";
const SCHEDULE: &str = "019f0000-0000-7000-8000-000000000003";
const RUN: &str = "019f0000-0000-7000-8000-000000000005";
const MACHINE: &str = "019f0000-0000-7000-8000-000000000006";
const OTHER_MACHINE: &str = "019f0000-0000-7000-8000-000000000007";

fn organization(id: &str) -> OrganizationId {
    serde_json::from_value(json!(id)).unwrap()
}

/// Polls a future that performs no I/O and is ready at its first poll.
fn ready<Output>(future: impl Future<Output = Output>) -> Output {
    let mut future = std::pin::pin!(future);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match future.as_mut().poll(&mut context) {
        std::task::Poll::Ready(output) => output,
        std::task::Poll::Pending => panic!("a test exchange performs no I/O"),
    }
}

fn command(operation: Value) -> ScheduleCommand {
    serde_json::from_value(json!({
        "caller": {"kind": "session", "session": {"machineId": MACHINE, "sessionId": "provider/session-1"}},
        "operation": operation,
    }))
    .unwrap()
}

fn disable() -> ScheduleCommand {
    command(json!({"kind": "disable", "operationId": OPERATION, "scheduleId": SCHEDULE}))
}

fn disabled_answer(schedule_id: &str) -> ScheduleAnswer {
    serde_json::from_value(json!({
        "kind": "disabled", "operationId": OPERATION,
        "schedule": {
            "scheduleId": schedule_id,
            "target": {"machineId": MACHINE, "sessionId": "provider/session-1"},
            "threadOwnership": "ownThread", "timing": {"kind": "interval", "seconds": 900},
            "runTimeoutSeconds": 3600, "state": "disabled",
            "creator": {"kind": "session", "session": {"machineId": MACHINE, "sessionId": "provider/session-1"}},
            "createdAt": "2030-01-01T10:00:00Z", "anchorAt": "2030-01-01T10:00:00Z",
            "nextDueAt": null, "endsAt": {"kind": "none"}, "updatedAt": "2030-01-01T10:00:00Z",
        },
    }))
    .unwrap()
}

fn unavailable(request: &ScheduleCommand) -> ScheduleOperationError {
    ScheduleOperationError::about(
        &request.operation,
        ScheduleErrorCode::CentralUnavailable,
        ScheduleErrorStage::Link,
        ScheduleErrorClass::BrieflyUnavailable {},
        ScheduleNextAction::RetrySameOperation,
    )
    .unwrap()
}

fn dispatch_command(
    request: ScheduleCommand,
    reply: ScheduleCommandReply,
) -> Result<ScheduleCommandReply, CorrelatedDispatchError<ScheduleReplyMismatch>> {
    ready(dispatch_correlated::<ScheduleCommandRpc, _, _>(
        &organization(ORGANIZATION),
        Envelope {
            target: organization(ORGANIZATION),
            body: request,
        },
        |_| async { reply },
    ))
    .map(|envelope| envelope.body)
}

fn refused(
    mismatch: ScheduleReplyMismatch,
) -> Result<ScheduleCommandReply, CorrelatedDispatchError<ScheduleReplyMismatch>> {
    Err(CorrelatedDispatchError::InvalidReply(mismatch))
}

#[test]
fn a_command_reply_is_accepted_only_when_it_answers_its_request() {
    let request = disable();
    let subject = request.operation.subject();
    let reply = |result| ScheduleCommandReply {
        subject: subject.clone(),
        result,
    };

    let answered = reply(ScheduleResult::Answered(disabled_answer(SCHEDULE)));
    assert_eq!(
        dispatch_command(request.clone(), answered.clone()),
        Ok(answered)
    );
    let failed = reply(ScheduleResult::Failed(unavailable(&request)));
    assert_eq!(
        dispatch_command(request.clone(), failed.clone()),
        Ok(failed)
    );

    let other_subject =
        command(json!({"kind": "disable", "operationId": OTHER, "scheduleId": SCHEDULE}))
            .operation
            .subject();
    let mut echoes_other = reply(ScheduleResult::Answered(disabled_answer(SCHEDULE)));
    echoes_other.subject = other_subject;
    assert_eq!(
        dispatch_command(request.clone(), echoes_other),
        refused(ScheduleReplyMismatch::OtherRequest)
    );
    assert_eq!(
        dispatch_command(
            request.clone(),
            reply(ScheduleResult::Answered(disabled_answer(OTHER)))
        ),
        refused(ScheduleReplyMismatch::AnswerDoesNotFit)
    );
    let mut forgets_schedule = unavailable(&request);
    forgets_schedule.schedule_id = None;
    assert_eq!(
        dispatch_command(request, reply(ScheduleResult::Failed(forgets_schedule))),
        refused(ScheduleReplyMismatch::ErrorConcernsOtherRequest)
    );
}

fn session(name: &str) -> Value {
    json!({"machineId": MACHINE, "sessionId": name})
}

/// A listed schedule, without its instruction, targeting `target`.
fn listed_schedule(schedule_id: &str, target: &str) -> Value {
    json!({
        "scheduleId": schedule_id, "target": session(target),
        "threadOwnership": "ownThread",
        "timing": {"kind": "interval", "seconds": 900},
        "runTimeoutSeconds": 3600, "state": "active",
        "creator": {"kind": "session", "session": session("provider/a")},
        "createdAt": "2030-01-01T10:00:00Z", "anchorAt": "2030-01-01T10:00:00Z",
        "nextDueAt": null, "endsAt": {"kind": "none"},
        "updatedAt": "2030-01-01T10:00:00Z",
    })
}

/// A reply to `request` carrying a schedule page with the page fields it echoes.
fn listed_reply(
    request: &ScheduleCommand,
    limit: u16,
    after_schedule_id: Option<&str>,
    schedules: Vec<Value>,
) -> ScheduleCommandReply {
    ScheduleCommandReply {
        subject: request.operation.subject(),
        result: ScheduleResult::Answered(
            serde_json::from_value(json!({
                "kind": "listed", "limit": limit, "afterScheduleId": after_schedule_id,
                "schedules": schedules, "nextAfterScheduleId": null,
            }))
            .unwrap(),
        ),
    }
}

#[test]
fn a_schedule_page_for_another_session_never_crosses_the_link() {
    // Arrange: a list of session A's schedules, answered with session B's.
    let request = command(json!({"kind": "list", "target": session("provider/a")}));
    let page =
        |target: &str| listed_reply(&request, 50, None, vec![listed_schedule(SCHEDULE, target)]);

    // Act and assert
    assert!(dispatch_command(request.clone(), page("provider/a")).is_ok());
    assert_eq!(
        dispatch_command(request.clone(), page("provider/b")),
        refused(ScheduleReplyMismatch::AnswerDoesNotFit)
    );
}

#[test]
fn a_schedule_page_for_another_page_or_beyond_its_limit_never_crosses_the_link() {
    // Arrange: a continuation after SCHEDULE, one schedule per page.
    let request = command(json!({"kind": "list", "limit": 1, "afterScheduleId": SCHEDULE}));
    let next = "019f0000-0000-7000-8000-000000000008";

    // Act and assert: only the continuation itself, within its limit, crosses.
    let own = listed_reply(
        &request,
        1,
        Some(SCHEDULE),
        vec![listed_schedule(OTHER, "provider/a")],
    );
    assert_eq!(dispatch_command(request.clone(), own.clone()), Ok(own));
    let first_page = listed_reply(
        &request,
        1,
        None,
        vec![listed_schedule(SCHEDULE, "provider/a")],
    );
    assert_eq!(
        dispatch_command(request.clone(), first_page),
        refused(ScheduleReplyMismatch::AnswerDoesNotFit)
    );
    let oversized = listed_reply(
        &request,
        1,
        Some(SCHEDULE),
        vec![
            listed_schedule(OTHER, "provider/a"),
            listed_schedule(next, "provider/a"),
        ],
    );
    assert_eq!(
        dispatch_command(request, oversized),
        refused(ScheduleReplyMismatch::AnswerDoesNotFit)
    );
}

#[test]
fn a_command_for_another_organization_never_reaches_its_route() {
    let routed = AtomicBool::new(false);
    let request = disable();
    let reply = ScheduleCommandReply {
        subject: request.operation.subject(),
        result: ScheduleResult::Failed(unavailable(&request)),
    };
    let dispatched = ready(dispatch_correlated::<ScheduleCommandRpc, _, _>(
        &organization(ORGANIZATION),
        Envelope {
            target: organization(OTHER_ORGANIZATION),
            body: request,
        },
        |_| async {
            routed.store(true, Ordering::SeqCst);
            reply
        },
    ));
    assert!(matches!(
        dispatched,
        Err(CorrelatedDispatchError::TargetMismatch)
    ));
    assert!(!routed.load(Ordering::SeqCst));
}

fn start_wire() -> Value {
    json!({
        "runId": RUN, "scheduleId": SCHEDULE, "attempt": 0, "dueAt": "2030-01-01T10:00:00Z",
        "machineId": MACHINE, "sessionId": "provider/session-1",
        "frozenInstruction": "summarise yesterday's merges", "openIfUnloaded": true,
    })
}

#[test]
fn a_run_start_always_opens_an_unloaded_session_and_refuses_unknown_fields() {
    let start: StartScheduleRun = serde_json::from_value(start_wire()).unwrap();
    assert_eq!(serde_json::to_value(&start).unwrap(), start_wire());
    let target: ScheduleRunTarget =
        serde_json::from_value(json!({"organizationId": ORGANIZATION, "machineId": MACHINE}))
            .unwrap();
    assert!(start.is_addressed_to(&target));

    let mut stays_closed = start_wire();
    stays_closed["openIfUnloaded"] = json!(false);
    let mut silent = start_wire();
    silent.as_object_mut().unwrap().remove("openIfUnloaded");
    let mut extra = start_wire();
    extra["deliverNow"] = json!(true);
    let mut fifth_try = start_wire();
    fifth_try["attempt"] = json!(4);
    for refused in [stays_closed, silent, extra, fifth_try] {
        assert!(
            serde_json::from_value::<StartScheduleRun>(refused.clone()).is_err(),
            "{refused}"
        );
    }

    let schema = serde_json::to_value(schemars::schema_for!(StartScheduleRun)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(validator.is_valid(&start_wire()));
    let mut closed = start_wire();
    closed["openIfUnloaded"] = json!(false);
    assert!(!validator.is_valid(&closed));
}

#[test]
fn a_run_start_receipt_is_accepted_only_for_its_own_run_and_try() {
    let start: StartScheduleRun = serde_json::from_value(start_wire()).unwrap();
    let context = StartScheduleRunRpc::reply_context(&start);
    let receipt = |run: &str, attempt: u8| -> StartScheduleRunReceipt {
        serde_json::from_value(json!({"runId": run, "attempt": attempt})).unwrap()
    };
    assert_eq!(
        StartScheduleRunRpc::check_reply(context.clone(), receipt(RUN, 0)),
        Ok(receipt(RUN, 0))
    );
    assert_eq!(
        StartScheduleRunRpc::check_reply(context.clone(), receipt(RUN, 1)),
        Err(ScheduleReplyMismatch::OtherRun)
    );
    assert_eq!(
        StartScheduleRunRpc::check_reply(context, receipt(OTHER, 0)),
        Err(ScheduleReplyMismatch::OtherRun)
    );
}

#[test]
fn every_run_outcome_round_trips_and_a_report_is_answered_only_for_its_try() {
    let outcomes = [
        json!({"kind": "turnAccepted", "acceptedAt": "2030-01-01T10:00:05Z"}),
        json!({"kind": "startFailed", "reason": "sessionBusy"}),
        json!({"kind": "turnFinished"}),
        json!({"kind": "turnFailed", "summary": "the model refused"}),
    ];
    for outcome in outcomes {
        let wire = json!({"runId": RUN, "attempt": 2, "outcome": outcome});
        let report: ReportScheduleRunOutcome = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&report).unwrap(), wire);
        let mut extra = outcome.clone();
        extra["retryAt"] = json!("2030-01-01T10:05:00Z");
        assert!(serde_json::from_value::<ScheduleRunOutcome>(extra).is_err());
    }
    assert!(
        serde_json::from_value::<ScheduleRunOutcome>(json!({"kind": "turnFailed", "summary": ""}))
            .is_err()
    );

    let report: ReportScheduleRunOutcome = serde_json::from_value(
        json!({"runId": RUN, "attempt": 2, "outcome": {"kind": "turnFinished"}}),
    )
    .unwrap();
    let context = ReportScheduleRunOutcomeRpc::reply_context(&report);
    let reply = |attempt: u8| ScheduleRunReportReply {
        run_id: report.run_id.clone(),
        attempt: serde_json::from_value(json!(attempt)).unwrap(),
        report_kind: ScheduleRunReportKind::TurnFinished,
        result: ScheduleRunReportResult::Recorded {},
    };
    assert_eq!(
        ReportScheduleRunOutcomeRpc::check_reply(context.clone(), reply(2)),
        Ok(reply(2))
    );
    assert_eq!(
        ReportScheduleRunOutcomeRpc::check_reply(context, reply(3)),
        Err(ScheduleReplyMismatch::OtherRun)
    );
    assert!(
        serde_json::from_value::<ScheduleRunReportReply>(json!({
            "runId": RUN, "attempt": 2, "reportKind": "turnFinished",
            "result": {"kind": "recorded", "note": "x"},
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<ScheduleRunReportReply>(json!({
            "runId": RUN, "attempt": 2, "result": {"kind": "recorded"},
        }))
        .is_err(),
        "an acknowledgement always names which report it is for"
    );
}

#[test]
fn an_acknowledgement_for_one_report_never_answers_another_report_of_the_same_try() {
    // Arrange: the Mac reported the turn accepted, then reports it finished, for one try.
    let finished: ReportScheduleRunOutcome = serde_json::from_value(
        json!({"runId": RUN, "attempt": 1, "outcome": {"kind": "turnFinished"}}),
    )
    .unwrap();
    let acknowledgement = |kind: &str, result: &str| -> ScheduleRunReportReply {
        serde_json::from_value(json!({
            "runId": RUN, "attempt": 1, "reportKind": kind, "result": {"kind": result},
        }))
        .unwrap()
    };

    // Act
    let context = || ReportScheduleRunOutcomeRpc::reply_context(&finished);
    let for_acceptance = ReportScheduleRunOutcomeRpc::check_reply(
        context(),
        acknowledgement("turnAccepted", "alreadyRecorded"),
    );
    let for_finish = ReportScheduleRunOutcomeRpc::check_reply(
        context(),
        acknowledgement("turnFinished", "alreadyRecorded"),
    );

    // Assert: only the finish's own acknowledgement settles the finish report.
    assert_eq!(for_acceptance, Err(ScheduleReplyMismatch::OtherReport));
    assert_eq!(
        for_finish,
        Ok(acknowledgement("turnFinished", "alreadyRecorded"))
    );
    for (outcome, kind) in [
        (
            json!({"kind": "turnAccepted", "acceptedAt": "2030-01-01T10:00:05Z"}),
            ScheduleRunReportKind::TurnAccepted,
        ),
        (
            json!({"kind": "startFailed", "reason": "macOffline"}),
            ScheduleRunReportKind::StartFailed,
        ),
        (
            json!({"kind": "turnFinished"}),
            ScheduleRunReportKind::TurnFinished,
        ),
        (
            json!({"kind": "turnFailed", "summary": "the model refused"}),
            ScheduleRunReportKind::TurnFailed,
        ),
    ] {
        let decoded: ScheduleRunOutcome = serde_json::from_value(outcome).unwrap();
        assert_eq!(decoded.kind(), kind);
    }
}

fn this_mac(machine: &str) -> ScheduleRunTarget {
    serde_json::from_value(json!({"organizationId": ORGANIZATION, "machineId": machine})).unwrap()
}

#[test]
fn a_start_for_a_session_on_another_mac_never_reaches_the_handler() {
    // Arrange: Mac A takes starts; one envelope to Mac A carries a start for Mac B's session.
    let mac_a = this_mac(MACHINE);
    let own: StartScheduleRun = serde_json::from_value(start_wire()).unwrap();
    let mut wire_for_b = start_wire();
    wire_for_b["machineId"] = json!(OTHER_MACHINE);
    let for_b: StartScheduleRun = serde_json::from_value(wire_for_b).unwrap();
    let receipt: StartScheduleRunReceipt =
        serde_json::from_value(json!({"runId": RUN, "attempt": 0})).unwrap();
    let take = |start: StartScheduleRun, target: ScheduleRunTarget| {
        let handled = AtomicBool::new(false);
        let outcome = ready(dispatch_start_schedule_run(
            &mac_a,
            Envelope {
                target,
                body: start,
            },
            |_| async {
                handled.store(true, Ordering::SeqCst);
                receipt.clone()
            },
        ));
        (outcome, handled.load(Ordering::SeqCst))
    };

    // Act
    let (taken, own_handled) = take(own.clone(), mac_a.clone());
    let (crossed, crossed_handled) = take(for_b, mac_a.clone());
    let (elsewhere, elsewhere_handled) = take(own, this_mac(OTHER_MACHINE));

    // Assert: only a start for this Mac's own session is handled.
    assert_eq!(
        taken,
        Ok(Envelope {
            target: mac_a,
            body: receipt.clone()
        })
    );
    assert!(own_handled);
    assert_eq!(crossed, Err(StartDispatchRefusal::AddressedToAnotherMac));
    assert!(
        !crossed_handled,
        "the handler never sees another Mac's start"
    );
    assert_eq!(elsewhere, Err(StartDispatchRefusal::TargetMismatch));
    assert!(!elsewhere_handled);
}
