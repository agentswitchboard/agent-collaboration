//! Tier 1: a run's start and report on the machine link. A start always opens an unloaded
//! session and is addressed, by its one envelope builder, to the Mac that holds its session; a
//! Mac hands only its own session's start to its handler, and its handler's receipt only for the
//! start's own run and try; the sender accepts a receipt only in an envelope from the start's own
//! Mac and organization. A report is acknowledged only for its own run, try and kind.
use super::{
    ReportScheduleRunOutcome, ReportScheduleRunOutcomeRpc, ScheduleReplyMismatch,
    ScheduleRunOutcome, ScheduleRunReportKind, ScheduleRunReportReply, ScheduleRunReportResult,
    ScheduleRunTarget, StartDispatchRefusal, StartReceiptRefusal, StartScheduleRun,
    StartScheduleRunReceipt, dispatch_start_schedule_run, expect_start_schedule_run_receipt,
    start_schedule_run_envelope,
};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{CorrelatedRpc, Envelope};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};

const ORGANIZATION: &str = "019f0000-0000-7000-8000-0000000000a1";
const OTHER_ORGANIZATION: &str = "019f0000-0000-7000-8000-0000000000a2";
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

fn start_wire() -> Value {
    json!({
        "runId": RUN, "scheduleId": SCHEDULE, "attempt": 0, "dueAt": "2030-01-01T10:00:00Z",
        "machineId": MACHINE, "sessionId": "provider/session-1",
        "frozenInstruction": "summarise yesterday's merges", "openIfUnloaded": true, "runTimeoutSeconds": 3600,
    })
}

fn this_mac(machine: &str) -> ScheduleRunTarget {
    serde_json::from_value(json!({"organizationId": ORGANIZATION, "machineId": machine})).unwrap()
}

#[test]
fn a_run_start_always_opens_an_unloaded_session_and_refuses_unknown_fields() {
    let start: StartScheduleRun = serde_json::from_value(start_wire()).unwrap();
    assert_eq!(serde_json::to_value(&start).unwrap(), start_wire());
    assert!(start.is_addressed_to(&this_mac(MACHINE)));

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

/// A reply envelope from `machine` in `organization_id`, carrying the receipt for `run`'s try.
fn receipt_from(
    organization_id: &str,
    machine: &str,
    run: &str,
    attempt: u8,
) -> Envelope<ScheduleRunTarget, StartScheduleRunReceipt> {
    Envelope {
        target: serde_json::from_value(
            json!({"organizationId": organization_id, "machineId": machine}),
        )
        .unwrap(),
        body: serde_json::from_value(
            json!({"runId": run, "attempt": attempt, "admission":"accepted"}),
        )
        .unwrap(),
    }
}

/// The start for MACHINE's session, as decoded from its wire form.
fn start() -> StartScheduleRun {
    serde_json::from_value(start_wire()).unwrap()
}

/// The sender's check of `reply` against the start for MACHINE's session in ORGANIZATION.
fn check_start_receipt(
    reply: Envelope<ScheduleRunTarget, StartScheduleRunReceipt>,
) -> Result<StartScheduleRunReceipt, StartReceiptRefusal> {
    expect_start_schedule_run_receipt(organization(ORGANIZATION), &start()).check_reply(reply)
}

#[test]
fn a_run_start_receipt_is_accepted_only_for_its_own_run_and_try() {
    // Arrange
    let own = receipt_from(ORGANIZATION, MACHINE, RUN, 0);

    // Act and assert: the start's own Mac answering for its own run and try is accepted;
    // the same Mac naming another run or try is not.
    assert_eq!(check_start_receipt(own.clone()), Ok(own.body));
    for (run, attempt) in [(RUN, 1), (OTHER, 0)] {
        assert_eq!(
            check_start_receipt(receipt_from(ORGANIZATION, MACHINE, run, attempt)),
            Err(StartReceiptRefusal::InvalidReceipt(
                ScheduleReplyMismatch::OtherRun
            )),
            "{run} try {attempt}"
        );
    }
}

#[test]
fn a_run_start_receipt_from_another_mac_is_refused_even_for_its_run_and_try() {
    // Act
    let refused = check_start_receipt(receipt_from(ORGANIZATION, OTHER_MACHINE, RUN, 0));

    // Assert
    assert_eq!(refused, Err(StartReceiptRefusal::TargetMismatch));
}

#[test]
fn a_run_start_receipt_from_another_organization_is_refused_even_from_its_mac() {
    // Act
    let refused = check_start_receipt(receipt_from(OTHER_ORGANIZATION, MACHINE, RUN, 0));

    // Assert
    assert_eq!(refused, Err(StartReceiptRefusal::TargetMismatch));
}

#[test]
fn a_start_envelope_always_addresses_the_mac_that_holds_its_session() {
    // Arrange: a start for MACHINE's session, and one for OTHER_MACHINE's.
    let start: StartScheduleRun = serde_json::from_value(start_wire()).unwrap();
    let mut wire_for_other = start_wire();
    wire_for_other["machineId"] = json!(OTHER_MACHINE);
    let for_other: StartScheduleRun = serde_json::from_value(wire_for_other).unwrap();

    // Act
    let envelope = start_schedule_run_envelope(organization(ORGANIZATION), start.clone());
    let other_envelope = start_schedule_run_envelope(organization(ORGANIZATION), for_other);

    // Assert: each envelope names its own session's Mac, so the Mac takes it.
    assert_eq!(envelope.target, this_mac(MACHINE));
    assert_eq!(envelope.body, start);
    assert_eq!(other_envelope.target, this_mac(OTHER_MACHINE));
    assert!(other_envelope.body.is_addressed_to(&other_envelope.target));
    let receipt: StartScheduleRunReceipt =
        serde_json::from_value(json!({"runId": RUN, "attempt": 0, "admission": "accepted"}))
            .unwrap();
    let taken = ready(dispatch_start_schedule_run(
        &this_mac(MACHINE),
        envelope,
        |_| async { receipt.clone() },
    ));
    assert_eq!(taken.map(|taken| taken.body), Ok(receipt.clone()));
    let mut wrong_try = receipt;
    wrong_try.attempt = serde_json::from_value(json!(1)).unwrap();
    let refused = ready(dispatch_start_schedule_run(
        &this_mac(MACHINE),
        start_schedule_run_envelope(organization(ORGANIZATION), start),
        |_| async { wrong_try },
    ));
    assert_eq!(
        refused,
        Err(StartDispatchRefusal::InvalidReceipt(
            ScheduleReplyMismatch::OtherRun
        ))
    );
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
        serde_json::from_value(json!({"runId": RUN, "attempt": 0, "admission": "accepted"}))
            .unwrap();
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
