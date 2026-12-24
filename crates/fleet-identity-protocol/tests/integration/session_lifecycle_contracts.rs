//! Literal protocol cases are checked against exhaustive Rust matches.

use fleet_identity_protocol::{
    AgentProgram, EndFleetSession, EndFleetSessionReply, EndSessionTarget, EndedSessionCause,
    EndedSessionsPage, EndedSessionsSince, HarnessKind, PresentedSessionSecret,
    RegisterFleetSession, RegisterFleetSessionReply, RegisterMode, RegisterSessionRefusal,
    RouterEndCause, SessionCreator, SessionKind, SessionSettlement,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use workspace_ids::SessionRef;

const SESSION: &str = "019a3dce-2000-7000-8000-000000000001";
const WORKSPACE: &str = "019a3dce-2000-7000-8000-000000000002";
const MACHINE: &str = "019a3dce-2000-7000-8000-000000000003";
const SECRET: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const TIME: &str = "2026-11-22T20:01:02.003Z";
const AGENT_SESSION: &str = "harness/thread";

fn register(creator: Value, session_kind: Value, workspace: Value, mode: &str) -> Value {
    json!({
        "agentSessionId": AGENT_SESSION, "workspaceId": workspace, "agentProgram": "codex",
        "sessionKind": session_kind, "creator": creator, "mode": {"kind": mode},
    })
}

#[test]
fn register_requests_cover_both_kinds_modes_creators_and_workspace_choices() {
    for (creator, session_kind, workspace, mode, expected) in [
        (
            json!({"kind":"routerOperator"}),
            json!({"kind":"ordinary"}),
            json!(WORKSPACE),
            "initial",
            ("routerOperator", "ordinary", true, "initial"),
        ),
        (
            json!({"kind":"session","sessionId":SESSION,"presented":{"kind":"secret","secret":SECRET}}),
            json!({"kind":"delegate","parent":SESSION}),
            Value::Null,
            "crashRecovery",
            ("session/secret", "delegate", false, "crashRecovery"),
        ),
        (
            json!({"kind":"session","sessionId":SESSION,"presented":{"kind":"nothing"}}),
            json!({"kind":"ordinary"}),
            json!(WORKSPACE),
            "initial",
            ("session/nothing", "ordinary", true, "initial"),
        ),
        (
            json!({"kind":"centralGrant","grant":SECRET,"execution":{"operationId":SESSION,"mode":"auto","access":"workspaceWrite"}}),
            json!({"kind":"delegate","parent":SESSION}),
            json!(WORKSPACE),
            "initial",
            ("centralGrant", "delegate", true, "initial"),
        ),
        (
            json!({"kind":"sessionAdmissionApproval","approvalId":SESSION}),
            json!({"kind":"ordinary"}),
            json!(WORKSPACE),
            "initial",
            ("sessionAdmissionApproval", "ordinary", true, "initial"),
        ),
    ] {
        let request: RegisterFleetSession =
            assert_case(register(creator, session_kind, workspace, mode));
        let creator = match request.creator {
            SessionCreator::RouterOperator {} => "routerOperator",
            SessionCreator::Session {
                session_id,
                presented,
            } => {
                assert_eq!(session_id.as_str(), SESSION);
                match presented {
                    PresentedSessionSecret::Secret { secret } => {
                        assert_eq!(secret.expose_secret(), SECRET);
                        "session/secret"
                    }
                    PresentedSessionSecret::Nothing {} => "session/nothing",
                }
            }
            SessionCreator::CentralGrant { grant, execution } => {
                assert_eq!(execution.operation_id.as_str(), SESSION);
                assert_eq!(grant.expose_secret(), SECRET);
                assert!(!format!("{grant:?}").contains(SECRET));
                "centralGrant"
            }
            SessionCreator::SessionAdmissionApproval { approval_id } => {
                assert_eq!(approval_id.as_str(), SESSION);
                "sessionAdmissionApproval"
            }
        };
        let kind = match request.session_kind {
            SessionKind::Ordinary {} => "ordinary",
            SessionKind::Delegate { parent } => {
                assert_eq!(parent.as_str(), SESSION);
                "delegate"
            }
        };
        let mode = match request.mode {
            RegisterMode::Initial {} => "initial",
            RegisterMode::CrashRecovery {} => "crashRecovery",
        };
        if let Some(workspace) = &request.workspace_id {
            assert_eq!(workspace.as_str(), WORKSPACE);
        }
        assert_eq!(request.agent_session_id.as_str(), AGENT_SESSION);
        assert!(matches!(
            request.agent_program,
            AgentProgram::BuiltIn(HarnessKind::Codex)
        ));
        assert_eq!(
            (creator, kind, request.workspace_id.is_some(), mode),
            expected
        );
    }
}

#[test]
fn register_reads_an_omitted_or_null_workspace_as_none() {
    let null = register(
        json!({"kind":"routerOperator"}),
        json!({"kind":"ordinary"}),
        Value::Null,
        "initial",
    );
    let mut omitted = null.clone();
    omitted.as_object_mut().unwrap().remove("workspaceId");
    for request in [null, omitted] {
        let decoded: RegisterFleetSession = serde_json::from_value(request).unwrap();
        assert_eq!(decoded.workspace_id, None);
    }
}

#[test]
fn register_agent_program_accepts_built_in_strings_and_named_custom_records() {
    let request = register(
        json!({"kind":"routerOperator"}),
        json!({"kind":"ordinary"}),
        json!(WORKSPACE),
        "initial",
    );
    for spelling in ["codex", "claude", "cursor", "antigravity"] {
        let mut positive = request.clone();
        positive["agentProgram"] = json!(spelling);
        assert_case::<RegisterFleetSession>(positive);
    }
    let mut custom = request.clone();
    custom["agentProgram"] = json!({"custom":{"id":"my-agent","name":"My agent"}});
    assert_case::<RegisterFleetSession>(custom);
    for malformed in [
        json!("custom"),
        json!({"custom":{"id":"-invalid","name":"My agent"}}),
        json!({"custom":{"id":"ok","name":" Bad"}}),
        json!({"custom":["ok","Name"]}),
        json!({"codex":null}),
        json!(["codex"]),
        json!("unknownHarness"),
        Value::Null,
    ] {
        let mut negative = request.clone();
        negative["agentProgram"] = malformed;
        assert_rejected::<RegisterFleetSession>(&negative);
    }
}

#[test]
fn register_replies_have_every_creator_admission_and_final_case() {
    let refusals = [
        "workspaceRequired",
        "workspaceNotFound",
        "workspaceNotActive",
        "workspaceNotAllowed",
        "crossWorkspaceDelegateDenied",
        "machineOwnerNotMember",
        "creatorNotAllowed",
        "parentNotValid",
        "admissionApprovalNotUsable",
    ];
    let mut cases = vec![
        (
            json!({"result":"registered","centralSessionId":SESSION,"address":address(),"secret":SECRET}),
            "registered".to_owned(),
        ),
        (
            json!({"result":"alreadyRegistered"}),
            "alreadyRegistered".to_owned(),
        ),
        (json!({"result":"addressEnded"}), "addressEnded".to_owned()),
        (json!({"result":"noSecret"}), "noSecret".to_owned()),
        (
            json!({"result":"noSuchSession"}),
            "noSuchSession".to_owned(),
        ),
        (json!({"result":"sessionEnded"}), "sessionEnded".to_owned()),
        (json!({"result":"wrongSecret"}), "wrongSecret".to_owned()),
    ];
    cases.extend(refusals.map(|reason| {
        (
            json!({"result":"refused","reason":{"kind":reason}}),
            format!("refused/{reason}"),
        )
    }));
    for (wire, tag) in cases {
        let actual = match assert_case(wire) {
            RegisterFleetSessionReply::Registered {
                central_session_id,
                address,
                secret,
            } => {
                assert_eq!(central_session_id.as_str(), SESSION);
                assert_address(&address);
                assert_eq!(secret.expose_secret(), SECRET);
                "registered".to_owned()
            }
            RegisterFleetSessionReply::AlreadyRegistered {} => "alreadyRegistered".to_owned(),
            RegisterFleetSessionReply::AddressEnded {} => "addressEnded".to_owned(),
            RegisterFleetSessionReply::Refused { reason } => format!(
                "refused/{}",
                match reason {
                    RegisterSessionRefusal::WorkspaceRequired {} => "workspaceRequired",
                    RegisterSessionRefusal::WorkspaceNotFound {} => "workspaceNotFound",
                    RegisterSessionRefusal::WorkspaceNotActive {} => "workspaceNotActive",
                    RegisterSessionRefusal::WorkspaceNotAllowed {} => "workspaceNotAllowed",
                    RegisterSessionRefusal::MachineOwnerNotMember {} => "machineOwnerNotMember",
                    RegisterSessionRefusal::CrossWorkspaceDelegateDenied {} => {
                        "crossWorkspaceDelegateDenied"
                    }
                    RegisterSessionRefusal::CreatorNotAllowed {} => "creatorNotAllowed",
                    RegisterSessionRefusal::ParentNotValid {} => "parentNotValid",
                    RegisterSessionRefusal::AdmissionApprovalNotUsable {} => {
                        "admissionApprovalNotUsable"
                    }
                }
            ),
            RegisterFleetSessionReply::NoSecret {} => "noSecret".to_owned(),
            RegisterFleetSessionReply::NoSuchSession {} => "noSuchSession".to_owned(),
            RegisterFleetSessionReply::SessionEnded {} => "sessionEnded".to_owned(),
            RegisterFleetSessionReply::WrongSecret {} => "wrongSecret".to_owned(),
        };
        assert_eq!(actual, tag);
    }
}

#[test]
fn end_requests_by_central_id_or_address_and_all_three_replies_are_closed() {
    for (target, cause, expected) in [
        (
            json!({"kind":"centralId","sessionId":SESSION,"attachmentGeneration":1}),
            "endedForGood",
            ("centralId", "endedForGood"),
        ),
        (
            json!({"kind":"address","agentSessionId":AGENT_SESSION}),
            "givenUp",
            ("address", "givenUp"),
        ),
    ] {
        let request: EndFleetSession = assert_case(json!({"target":target,"cause":{"kind":cause}}));
        let target = match request.target {
            EndSessionTarget::CentralId {
                session_id,
                attachment_generation,
            } => {
                assert_eq!(session_id.as_str(), SESSION);
                assert_eq!(
                    attachment_generation,
                    fleet_identity_protocol::AttachmentGeneration::INITIAL
                );
                "centralId"
            }
            EndSessionTarget::Address { agent_session_id } => {
                assert_eq!(agent_session_id.as_str(), AGENT_SESSION);
                "address"
            }
        };
        let cause = match request.cause {
            RouterEndCause::EndedForGood {} => "endedForGood",
            RouterEndCause::GivenUp {} => "givenUp",
        };
        assert_eq!((target, cause), expected);
    }

    for (wire, tag) in [
        (
            json!({"result":"settled","centralSessionId":SESSION,"address":address(),"settlement":settlement("givenUp")}),
            "settled",
        ),
        (
            json!({"result":"alreadySettled","centralSessionId":SESSION,"address":address(),"settlement":settlement("revoked")}),
            "alreadySettled",
        ),
        (json!({"result":"noSuchSession"}), "noSuchSession"),
    ] {
        let actual = match assert_case(wire) {
            EndFleetSessionReply::Settled {
                central_session_id,
                address,
                settlement,
            } => {
                assert_eq!(central_session_id.as_str(), SESSION);
                assert_address(&address);
                assert_eq!(settlement_cause(settlement), "givenUp");
                "settled"
            }
            EndFleetSessionReply::AlreadySettled {
                central_session_id,
                address,
                settlement,
            } => {
                assert_eq!(central_session_id.as_str(), SESSION);
                assert_address(&address);
                assert_eq!(settlement_cause(settlement), "revoked");
                "alreadySettled"
            }
            EndFleetSessionReply::NoSuchSession {} => "noSuchSession",
        };
        assert_eq!(actual, tag);
    }
}

#[test]
fn a_settlement_is_only_ended_and_a_router_names_only_its_own_two_causes() {
    for cause in ["endedForGood", "givenUp", "revoked", "machineRevoked"] {
        assert_eq!(settlement_cause(assert_case(settlement(cause))), cause);
    }
    assert_rejected::<SessionSettlement>(&settlement("timeRanOut"));
    assert_rejected::<SessionSettlement>(
        &json!({"state":"abandoned","cause":{"kind":"givenUp"},"time":TIME}),
    );
    for cause in ["revoked", "machineRevoked", "timeRanOut"] {
        assert_rejected::<EndFleetSession>(&json!({
            "target": {"kind":"centralId", "sessionId": SESSION, "attachmentGeneration": 1},
            "cause": {"kind": cause},
        }));
    }
}

#[test]
fn ended_since_defaults_its_cursor_and_limit_and_bounds_the_limit() {
    let first: EndedSessionsSince = serde_json::from_value(json!({"since": TIME})).unwrap();
    assert_eq!(first.after, None);
    assert_eq!(first.limit.get(), 100);
    let next: EndedSessionsSince = assert_case(json!({"since":TIME,"after":SESSION,"limit":1}));
    assert_eq!(
        next.after.map(|after| after.as_str().to_owned()).as_deref(),
        Some(SESSION)
    );
    for limit in [0, 101] {
        assert_rejected::<EndedSessionsSince>(&json!({"since":TIME,"limit":limit}));
    }
    assert_rejected::<EndedSessionsSince>(&json!({"since":TIME,"extra":true}));

    let last: EndedSessionsPage = assert_case(json!({
        "sessions": [{"centralSessionId":SESSION,"agentSessionId":AGENT_SESSION,
            "settlement":settlement("endedForGood")}],
        "next": null,
    }));
    assert_eq!(last.sessions.len(), 1);
    assert_eq!(last.next, None);
    let more = json!({"sessions": [], "next": {"since": TIME, "after": SESSION}});
    let page: EndedSessionsPage = serde_json::from_value(more.clone()).unwrap();
    assert_eq!(serde_json::to_value(&page).unwrap(), more);
    for cursor in [json!({"since": TIME}), json!({"after": SESSION})] {
        assert_rejected::<EndedSessionsPage>(&json!({"sessions": [], "next": cursor}));
    }
}

fn settlement_cause(settlement: SessionSettlement) -> &'static str {
    let SessionSettlement::Ended { cause, time } = settlement;
    assert_eq!(time.as_str(), TIME);
    match cause {
        EndedSessionCause::EndedForGood {} => "endedForGood",
        EndedSessionCause::GivenUp {} => "givenUp",
        EndedSessionCause::Revoked {} => "revoked",
        EndedSessionCause::MachineRevoked {} => "machineRevoked",
    }
}

fn settlement(cause: &str) -> Value {
    json!({"state":"ended","cause":{"kind":cause},"time":TIME})
}

fn address() -> Value {
    json!({"machineId":MACHINE,"sessionId":AGENT_SESSION})
}

fn assert_address(address: &SessionRef) {
    assert_eq!(address.machine_id.as_str(), MACHINE);
    assert_eq!(address.session_id.as_str(), AGENT_SESSION);
}

fn assert_case<T: DeserializeOwned + Serialize>(wire: Value) -> T {
    let decoded: T = serde_json::from_str(&wire.to_string()).unwrap();
    assert_eq!(serde_json::to_value(&decoded).unwrap(), wire);
    visit_record_negatives::<T>(&wire, "");
    decoded
}

fn assert_rejected<T: DeserializeOwned>(wire: &Value) {
    assert!(
        serde_json::from_str::<T>(&wire.to_string()).is_err(),
        "{} accepted {wire}",
        std::any::type_name::<T>(),
    );
}

// Visit every object in each literal, keeping the rest of the request or reply valid.
fn visit_record_negatives<T: DeserializeOwned>(root: &Value, pointer: &str) {
    let Some(fields) = root.pointer(pointer).and_then(Value::as_object) else {
        return;
    };

    let reject_replacement = |replacement| {
        let mut negative = root.clone();
        *negative.pointer_mut(pointer).unwrap() = replacement;
        assert_rejected::<T>(&negative);
    };

    let mut extra = fields.clone();
    extra.insert("unknownField".to_owned(), json!(true));
    reject_replacement(Value::Object(extra));
    reject_replacement(Value::Null);

    let tag = ["kind", "result", "state"]
        .into_iter()
        .find(|tag| fields.contains_key(*tag));
    let mut positional = fields
        .iter()
        .filter(|(key, _)| Some(key.as_str()) != tag)
        .map(|(_, value)| value.clone())
        .collect::<Vec<_>>();
    if let Some(tag) = tag {
        let mut invalid = fields.clone();
        invalid.insert(tag.to_owned(), json!("unknownTag"));
        reject_replacement(Value::Object(invalid));
    }

    // Force the tagged sequence's first value to be the real tag. Try every
    // field order, including each Serde-derived declaration's positional order.
    let mut check_array = |ordered: &[Value]| {
        let mut values = tag
            .map(|tag| fields[tag].clone())
            .into_iter()
            .collect::<Vec<_>>();
        values.extend_from_slice(ordered);
        reject_replacement(Value::Array(values));
    };
    permute(&mut positional, 0, &mut check_array);

    for field in fields.keys() {
        // `after` and `limit` of an ended-since question and a register's
        // `workspaceId` may be left out.
        if matches!(field.as_str(), "after" | "limit" | "workspaceId") {
            continue;
        }
        let mut missing = fields.clone();
        missing.remove(field);
        reject_replacement(Value::Object(missing));
        visit_record_negatives::<T>(root, &format!("{pointer}/{field}"));
    }
}

fn permute(values: &mut [Value], index: usize, visit: &mut impl FnMut(&[Value])) {
    if index == values.len() {
        visit(values);
    } else {
        for choice in index..values.len() {
            values.swap(index, choice);
            permute(values, index + 1, visit);
            values.swap(index, choice);
        }
    }
}

#[test]
fn central_grant_requires_the_complete_execution_binding() {
    for execution in [
        json!(null),
        json!({}),
        json!({"operationId":SESSION,"mode":" ","access":"workspaceWrite"}),
        json!({"operationId":SESSION,"mode":"auto","access":"fullAccess"}),
        json!({"operationId":"x".repeat(129),"mode":"auto","access":"workspaceWrite"}),
    ] {
        assert_rejected::<SessionCreator>(
            &json!({"kind":"centralGrant","grant":SECRET,"execution":execution}),
        );
    }
    assert_rejected::<SessionCreator>(&json!({"kind":"centralGrant","grant":SECRET}));
    assert_rejected::<RegisterSessionRefusal>(&json!({"kind":"workspaceCollaborationRequired"}));
}
