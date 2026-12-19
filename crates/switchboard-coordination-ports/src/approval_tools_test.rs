//! The approval tools' public contract as both transports carry it: a parent answer can never
//! be an unproven-call decision, the last page always names `next: null`, a write keeps the
//! caller's operation id or takes exactly one minted id, a lost write names that id and stays
//! distinct from a lost read, and every Central outcome keeps its typed fields. Oracles are the
//! DEL-15 specification's tables (R48 to R50), restated as literal wire JSON.
use hegel::generators as gs;
use serde_json::{Value, json};

use super::{
    ApprovalDecideArguments, ApprovalListArguments, ApprovalLostAnswer, ApprovalOperationId,
    ApprovalPassOnArguments, ApprovalToolRefusal, ApprovalToolResult, DecideApprovalAsSessionReply,
    ListApprovalsForSessionReply, MessageCallerRefusal, PassOnApprovalReply,
};
use crate::message_tools::{
    SESSION_NOT_ADMITTED_NEXT_STEP, SESSION_NOT_ADMITTED_STATE, UNKNOWN_SESSION_ADMIT_NEXT_STEP,
};

const REQUEST: &str = "019f0000-0000-7000-8000-000000000001";
const OPERATION: &str = "019f0000-0000-7000-8000-000000000002";
const MINTED: &str = "019f0000-0000-7000-8000-000000000003";
const SESSION: &str = "019f0000-0000-7000-8000-000000000004";
const PERSON: &str = "019f0000-0000-7000-8000-000000000005";
const AT: &str = "2026-12-05T10:00:00Z";

fn operation_id(text: &str) -> ApprovalOperationId {
    text.parse().unwrap()
}

#[test]
fn a_parent_answer_never_decodes_as_an_unproven_call_decision() {
    // Arrange: the wire `Answer` has three kinds; a parent may send only the first two.
    let decide = |answer: Value| json!({"callerSessionId": "provider/session", "requestId": REQUEST, "answer": answer});

    // Act / Assert
    assert!(
        serde_json::from_value::<ApprovalDecideArguments>(decide(
            json!({"kind": "approval", "optionId": 1})
        ))
        .is_ok()
    );
    assert!(
        serde_json::from_value::<ApprovalDecideArguments>(decide(
            json!({"kind": "question", "answer": {"kind": "declined"}})
        ))
        .is_ok()
    );
    assert!(
        serde_json::from_value::<ApprovalDecideArguments>(decide(
            json!({"kind": "unprovenCall", "decision": "allow"})
        ))
        .is_err(),
        "an unproven call is a person's to decide"
    );
    let schema = serde_json::to_string(&schemars::schema_for!(ApprovalDecideArguments)).unwrap();
    assert!(!schema.contains("unprovenCall"), "{schema}");
}

#[test]
fn the_last_page_always_names_next_null() {
    // Arrange
    let last = ApprovalToolResult::Returned(ListApprovalsForSessionReply::Page {
        items: Vec::new(),
        next: None,
    });
    let more = ApprovalToolResult::Returned(ListApprovalsForSessionReply::Page {
        items: Vec::new(),
        next: Some(REQUEST.parse().unwrap()),
    });

    // Act
    let last = serde_json::to_value(&last).unwrap();
    let more = serde_json::to_value(&more).unwrap();

    // Assert: `next` is present on both, null only at the end.
    assert_eq!(
        last,
        json!({"kind": "returned", "value": {"kind": "page", "items": [], "next": null}})
    );
    assert_eq!(more["value"]["next"], json!(REQUEST));
    let mut missing = last;
    missing["value"].as_object_mut().unwrap().remove("next");
    assert!(
        serde_json::from_value::<ApprovalToolResult<ListApprovalsForSessionReply>>(missing)
            .is_err()
    );
}

#[test]
fn a_list_without_a_cursor_asks_for_the_first_page() {
    let arguments: ApprovalListArguments =
        serde_json::from_value(json!({"callerSessionId": null})).unwrap();
    assert_eq!(arguments.cursor, None);
    assert!(
        serde_json::from_value::<ApprovalListArguments>(
            json!({"callerSessionId": null, "secret": "x"})
        )
        .is_err()
    );
}

#[test]
fn a_write_keeps_the_callers_operation_id_or_takes_one_minted_id() {
    // Arrange
    let supplied: ApprovalPassOnArguments = serde_json::from_value(json!({
        "callerSessionId": null, "requestId": REQUEST, "operationId": OPERATION
    }))
    .unwrap();
    let omitted: ApprovalPassOnArguments =
        serde_json::from_value(json!({"callerSessionId": null, "requestId": REQUEST})).unwrap();
    let mut mints = 0;

    // Act
    let kept = supplied.into_call(|| {
        mints += 1;
        operation_id(MINTED)
    });
    let minted = omitted.into_call(|| {
        mints += 1;
        operation_id(MINTED)
    });

    // Assert
    assert_eq!(kept.operation_id, operation_id(OPERATION));
    assert_eq!(minted.operation_id, operation_id(MINTED));
    assert_eq!(mints, 1, "only the omitted id is minted");
    assert_eq!(
        serde_json::to_value(minted.into_wire()).unwrap(),
        json!({"requestId": REQUEST, "operationId": MINTED})
    );
}

#[test]
fn a_decide_call_widens_the_parent_answer_to_the_wire_answer() {
    let arguments: ApprovalDecideArguments = serde_json::from_value(json!({
        "callerSessionId": null, "requestId": REQUEST,
        "answer": {"kind": "approval", "optionId": 2}, "operationId": OPERATION
    }))
    .unwrap();

    let wire = serde_json::to_value(
        arguments
            .into_call(|| panic!("a supplied id is never replaced"))
            .into_wire(),
    )
    .unwrap();

    assert_eq!(
        wire,
        json!({
            "requestId": REQUEST, "operationId": OPERATION,
            "value": {"kind": "approval", "optionId": 2}
        })
    );
}

#[test]
fn a_lost_write_names_its_operation_id_and_differs_from_a_lost_read() {
    // Arrange
    let write = ApprovalToolResult::<PassOnApprovalReply>::Refused(
        ApprovalToolRefusal::AnswerLost(ApprovalLostAnswer::Write {
            operation_id: operation_id(MINTED),
        }),
    );
    let read = ApprovalToolResult::<PassOnApprovalReply>::Refused(ApprovalToolRefusal::AnswerLost(
        ApprovalLostAnswer::Read {},
    ));

    // Act
    let write_json = serde_json::to_value(&write).unwrap();
    let read_json = serde_json::to_value(&read).unwrap();

    // Assert
    assert_eq!(
        write_json,
        json!({"kind": "refused", "value": {"kind": "answerLost", "reason": {
            "kind": "write", "operationId": MINTED
        }}})
    );
    assert_eq!(
        read_json,
        json!({"kind": "refused", "value": {"kind": "answerLost", "reason": {"kind": "read"}}})
    );
    let ApprovalToolResult::Refused(refusal) = &write else {
        panic!("a lost write is a refusal");
    };
    assert!(refusal.to_string().contains(MINTED));
}

#[test]
fn every_refusal_stage_has_its_own_wire_kind() {
    let stages = [
        (
            ApprovalToolRefusal::AuthenticationRequired,
            "authenticationRequired",
        ),
        (
            ApprovalToolRefusal::SessionNotAdmitted,
            "sessionNotAdmitted",
        ),
        (
            ApprovalToolRefusal::SessionProofNotAccepted,
            "sessionProofNotAccepted",
        ),
        (ApprovalToolRefusal::NoCentralLink, "noCentralLink"),
    ];
    for (refusal, kind) in stages {
        assert_eq!(
            serde_json::to_value(&refusal).unwrap(),
            json!({"kind": kind})
        );
    }
}

#[test]
fn approval_refusals_give_distinct_identity_and_admission_guidance() {
    let unknown = ApprovalToolRefusal::Caller(MessageCallerRefusal::UnknownSession);
    let unadmitted = ApprovalToolRefusal::SessionNotAdmitted;

    assert_eq!(
        unknown.to_string(),
        format!(
            "No session on this Mac matches the reported id. {UNKNOWN_SESSION_ADMIT_NEXT_STEP}"
        )
    );
    assert_eq!(
        unadmitted.to_string(),
        format!("{SESSION_NOT_ADMITTED_STATE}. {SESSION_NOT_ADMITTED_NEXT_STEP}")
    );
}

#[test]
fn central_outcomes_keep_their_typed_fields() {
    // Arrange: each outcome as Central sends it.
    let decide = [
        json!({"kind": "alreadyDecided", "by": {"kind": "person", "personId": PERSON}, "at": AT}),
        json!({"kind": "alreadyDecided", "by": {"kind": "session", "session": SESSION}, "at": AT}),
        json!({"kind": "personRequired"}),
        json!({"kind": "tooLate"}),
        json!({"kind": "notVisible"}),
        json!({"kind": "operationConflict"}),
        json!({"kind": "savedDecision", "decision": {
            "answer": {"kind": "approval", "optionId": 1},
            "by": {"kind": "session", "session": SESSION}
        }}),
    ];
    let pass_on = [
        json!({"kind": "passedOn", "to": {"kind": "session", "sessionId": SESSION}}),
        json!({"kind": "passedOn", "to": {"kind": "people"}}),
        json!({"kind": "alreadyDecided", "by": {"kind": "person", "personId": PERSON}, "at": AT}),
        json!({"kind": "tooLate"}),
        json!({"kind": "notVisible"}),
        json!({"kind": "operationConflict"}),
    ];

    // Act / Assert: each survives the tool result both ways, byte for byte.
    for reply in decide {
        let decoded: DecideApprovalAsSessionReply = serde_json::from_value(reply.clone()).unwrap();
        let result = serde_json::to_value(ApprovalToolResult::Returned(decoded)).unwrap();
        assert_eq!(result, json!({"kind": "returned", "value": reply}));
    }
    for reply in pass_on {
        let decoded: PassOnApprovalReply = serde_json::from_value(reply.clone()).unwrap();
        let result = serde_json::to_value(ApprovalToolResult::Returned(decoded)).unwrap();
        assert_eq!(result, json!({"kind": "returned", "value": reply}));
    }
}

/// A UUIDv7 with a drawn tail.
fn draw_id(case: &hegel::TestCase) -> String {
    let tail = case.draw(
        gs::integers::<u64>()
            .min_value(0)
            .max_value(0xffff_ffff_ffff),
    );
    format!("019f0000-0000-7000-8000-{tail:012x}")
}

#[hegel::test(test_cases = 200)]
fn any_supplied_operation_id_reaches_the_wire_unchanged(case: hegel::TestCase) {
    // Arrange
    let supplied = draw_id(&case);
    let request = draw_id(&case);
    let decide: ApprovalDecideArguments = serde_json::from_value(json!({
        "callerSessionId": null, "requestId": request,
        "answer": {"kind": "question", "answer": {"kind": "declined"}},
        "operationId": supplied
    }))
    .unwrap();

    // Act
    let wire = serde_json::to_value(
        decide
            .into_call(|| panic!("a supplied id is never replaced"))
            .into_wire(),
    )
    .unwrap();

    // Assert
    assert_eq!(wire["operationId"], json!(supplied));
    assert_eq!(wire["requestId"], json!(request));
}
