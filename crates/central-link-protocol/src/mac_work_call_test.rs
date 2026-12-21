use fleet_identity_protocol::{
    EndFleetSessionReply, EndedSessionsPage, OrganizationId, RegisterFleetSession,
    RegisterFleetSessionReply,
};
use fleet_rpc::Envelope;
use serde_json::{Value, json};

use super::{MacReplyExpectation, MacReplyMismatch, MacWorkCall, MacWorkRpc, NonMacWorkCall};
use crate::{
    CentralCall, CentralLinkRpc,
    approval_rpc::{
        DecideApprovalAsSessionRpc, ListApprovalsForSessionRpc, PassOnApprovalForSessionRpc,
        RaiseApprovalRpc, ReadApprovalForSessionRpc, StopApprovalRpc,
    },
    session_lifecycle_rpc::{EndFleetSessionRpc, EndedSessionsSinceRpc, RegisterFleetSessionRpc},
};

const ORGANIZATION: &str = "019f0000-0000-7000-8000-000000000001";
const SESSION: &str = "019f0000-0000-7000-8000-000000000002";
const OTHER_ORGANIZATION: &str = "019f0000-0000-7000-8000-000000000003";
const OTHER_SESSION: &str = "019f0000-0000-7000-8000-000000000004";
const WORKSPACE: &str = "019f0000-0000-7000-8000-000000000005";
const MACHINE: &str = "019f0000-0000-7000-8000-000000000006";

fn call(name: &str, target: Value, body: Value) -> CentralCall {
    serde_json::from_value(json!({"call": name, "envelope": {"target": target, "body": body}}))
        .unwrap()
}

#[test]
fn the_work_entry_exposes_the_nine_mac_markers() {
    fn admitted<Marker: MacWorkRpc>() {}

    admitted::<RaiseApprovalRpc>();
    admitted::<StopApprovalRpc>();
    admitted::<ListApprovalsForSessionRpc>();
    admitted::<ReadApprovalForSessionRpc>();
    admitted::<DecideApprovalAsSessionRpc>();
    admitted::<PassOnApprovalForSessionRpc>();
    admitted::<RegisterFleetSessionRpc>();
    admitted::<EndFleetSessionRpc>();
    admitted::<EndedSessionsSinceRpc>();
}

#[test]
fn engine_repair_belongs_only_to_a_person_link() {
    let request = call(
        "engineRepair",
        json!(ORGANIZATION),
        json!({"operation":"health"}),
    );
    assert!(matches!(
        MacReplyExpectation::from_request(&request),
        Err(NonMacWorkCall::Person)
    ));
}

#[test]
fn the_wire_classifier_identifies_driver_and_person_calls() {
    let registration = call(
        "registerRun",
        json!({"organizationId": ORGANIZATION}),
        json!({"routerRun": SESSION}),
    );
    let person = call(
        "listOrganizationWorkspaces",
        json!(ORGANIZATION),
        json!({"operationId": SESSION, "after": null, "limit": 7}),
    );

    assert!(matches!(
        MacReplyExpectation::from_request(&registration),
        Err(NonMacWorkCall::Registration)
    ));
    assert!(matches!(
        MacReplyExpectation::from_request(&person),
        Err(NonMacWorkCall::Person)
    ));
}

#[test]
fn register_checks_the_whole_reply_and_retains_the_expectation_after_each_mismatch() {
    let target: OrganizationId = ORGANIZATION.to_owned().try_into().unwrap();
    let request: RegisterFleetSession = serde_json::from_value(json!({
        "agentSessionId": "agent-session", "workspaceId": WORKSPACE,
        "agentProgram": "codex", "sessionKind": {"kind": "ordinary"},
        "creator": {"kind": "routerOperator"}, "mode": {"kind": "initial"}
    }))
    .unwrap();
    let expected = RegisterFleetSessionRpc::request(Envelope {
        target: target.clone(),
        body: request.clone(),
    });
    let (wire, check) = RegisterFleetSessionRpc::work_request(target.clone(), request)
        .prepare()
        .unwrap();
    assert_eq!(wire, expected);

    let wrong_kind = EndedSessionsSinceRpc::reply(Envelope {
        target: target.clone(),
        body: EndedSessionsPage {
            sessions: Vec::new(),
            next: None,
        },
    });
    let wrong_target = RegisterFleetSessionRpc::reply(Envelope {
        target: OTHER_ORGANIZATION.to_owned().try_into().unwrap(),
        body: RegisterFleetSessionReply::AlreadyRegistered {},
    });
    let invalid_for_operator = RegisterFleetSessionRpc::reply(Envelope {
        target: target.clone(),
        body: RegisterFleetSessionReply::NoSecret {},
    });

    assert_eq!(
        check.check(wrong_kind).unwrap_err(),
        MacReplyMismatch::WrongKind
    );
    assert_eq!(
        check.check(wrong_target).unwrap_err(),
        MacReplyMismatch::WrongTarget
    );
    assert_eq!(
        check.check(invalid_for_operator).unwrap_err(),
        MacReplyMismatch::InvalidForRequest
    );
    let fitting = RegisterFleetSessionReply::AlreadyRegistered {};
    let checked = check
        .check(RegisterFleetSessionRpc::reply(Envelope {
            target,
            body: fitting.clone(),
        }))
        .unwrap();
    assert_eq!(
        RegisterFleetSessionRpc::take_work_reply(checked),
        Some(fitting)
    );
}

#[test]
fn end_rejects_a_matching_envelope_that_names_another_session() {
    let request = call(
        "endFleetSession",
        json!(ORGANIZATION),
        json!({"target":{"kind":"centralId","sessionId":SESSION,"attachmentGeneration":1},"cause":{"kind":"givenUp"}}),
    );
    let (wire, check) = MacWorkCall(request.clone()).prepare().unwrap();
    assert_eq!(wire, request);
    let settled = |session: &str| {
        serde_json::from_value::<EndFleetSessionReply>(json!({
            "result": "settled", "centralSessionId": session,
            "address": {"machineId":MACHINE,"sessionId":"agent-session"},
            "settlement": {"state":"ended","cause":{"kind":"givenUp"},"time":"2026-11-22T20:01:02.003Z"},
        }))
        .unwrap()
    };
    let another_session = EndFleetSessionRpc::reply(Envelope {
        target: ORGANIZATION.to_owned().try_into().unwrap(),
        body: settled(OTHER_SESSION),
    });
    assert_eq!(
        check.check(another_session).unwrap_err(),
        MacReplyMismatch::InvalidForRequest
    );

    for fitting in [EndFleetSessionReply::NoSuchSession {}, settled(SESSION)] {
        let checked = check
            .check(EndFleetSessionRpc::reply(Envelope {
                target: ORGANIZATION.to_owned().try_into().unwrap(),
                body: fitting.clone(),
            }))
            .unwrap();
        assert_eq!(EndFleetSessionRpc::take_work_reply(checked), Some(fitting));
    }
}
