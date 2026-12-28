//! The endings every read call shares, against hand-written literal JSON.

use super::{ADDRESS, MACHINE_ID, address, assert_literal, assert_wire_refused};
use switchboard_session_calls::{
    AuthorizedSessionEnding, InspectBody, InspectResponse, LoadResponse, MachineReadEnding,
    PageResponse, SessionCallResponse, SessionReadEnding, SessionReadiness, SessionTargetError,
    StartAgainReason, UnavailableReason, WaitingApprovalsResponse, WaitingPromptState,
    WaitingPromptSummary,
};

const REFUSED: &str = r#"{"kind":"refused"}"#;
const REFUSED_REPLY: &str = r#"{"kind":"ending","ending":{"kind":"refused"}}"#;
const PRE_TARGET_UNAVAILABLE: &str = r#"{"kind":"preTargetEnding","ending":{"kind":"unavailable","machineId":"01890f2e-7b4c-7cc0-98c4-000000000001","reason":"authorityUnavailable"}}"#;

#[test]
fn every_authorized_ending_carries_the_full_read_address() {
    for (literal, expected) in [
        (
            format!(r#"{{"kind":"success","address":{ADDRESS}}}"#),
            AuthorizedSessionEnding::Success { address: address() },
        ),
        (
            format!(r#"{{"kind":"startAgain","address":{ADDRESS},"reason":"pinExpired"}}"#),
            AuthorizedSessionEnding::StartAgain {
                address: address(),
                reason: StartAgainReason::PinExpired,
            },
        ),
        (
            format!(r#"{{"kind":"unavailable","address":{ADDRESS},"reason":"recovering"}}"#),
            AuthorizedSessionEnding::Unavailable {
                address: address(),
                reason: UnavailableReason::Recovering,
            },
        ),
        (
            format!(r#"{{"kind":"cancelledOrTimedOut","address":{ADDRESS}}}"#),
            AuthorizedSessionEnding::CancelledOrTimedOut { address: address() },
        ),
    ] {
        assert_literal(&literal, &expected);
        let without_address = literal.replace(&format!(r#","address":{ADDRESS}"#), "");
        assert_wire_refused::<AuthorizedSessionEnding>(
            &without_address,
            "address",
            "missing field",
        );
    }

    for (reason, literal) in [
        (StartAgainReason::PinExpired, "pinExpired"),
        (StartAgainReason::HistoryReplaced, "historyReplaced"),
        (StartAgainReason::RunRestarted, "runRestarted"),
        (StartAgainReason::AttachmentChanged, "attachmentChanged"),
        (StartAgainReason::PositionUnknown, "positionUnknown"),
    ] {
        assert_literal(&format!(r#""{literal}""#), &reason);
    }
    for (reason, literal) in [
        (UnavailableReason::Recovering, "recovering"),
        (UnavailableReason::StoreUnavailable, "storeUnavailable"),
        (
            UnavailableReason::AuthorityUnavailable,
            "authorityUnavailable",
        ),
    ] {
        assert_literal(&format!(r#""{literal}""#), &reason);
    }
    assert_wire_refused::<StartAgainReason>(r#""stale""#, "stale", "unknown variant");
    assert_wire_refused::<StartAgainReason>(r#"{"pinExpired":null}"#, "string", "invalid type");
}

#[test]
fn a_session_refusal_has_no_field_that_could_name_the_session() {
    assert_literal(REFUSED, &SessionReadEnding::Refused);
    let authorized =
        format!(r#"{{"kind":"authorized","ending":{{"kind":"success","address":{ADDRESS}}}}}"#);
    assert_literal(
        &authorized,
        &SessionReadEnding::Authorized {
            ending: AuthorizedSessionEnding::Success { address: address() },
        },
    );

    for (field, value) in [
        ("address", ADDRESS),
        ("reason", r#""pinExpired""#),
        (
            "lastPosition",
            r#"{"kind":"inMemoryRun","routerRunId":"01890f2e-7b4c-7cc0-98c4-000000000003","event":"4"}"#,
        ),
        ("exists", "false"),
    ] {
        assert_wire_refused::<SessionReadEnding>(
            &format!(r#"{{"kind":"refused","{field}":{value}}}"#),
            field,
            "unknown field",
        );
    }
    assert_wire_refused::<SessionReadEnding>(r#"["refused"]"#, "object map", "invalid type");
}

#[test]
fn a_machine_ending_names_only_the_machine() {
    let unavailable = format!(
        r#"{{"kind":"unavailable","machineId":"{MACHINE_ID}","reason":"storeUnavailable"}}"#
    );
    let machine_id = MACHINE_ID.parse().unwrap();
    assert_literal(
        &unavailable,
        &MachineReadEnding::Unavailable {
            machine_id,
            reason: UnavailableReason::StoreUnavailable,
        },
    );
    assert_literal(r#"{"kind":"success"}"#, &MachineReadEnding::Success);
    assert_literal(REFUSED, &MachineReadEnding::Refused);
    assert_literal(
        &format!(r#"{{"kind":"cancelledOrTimedOut","machineId":"{MACHINE_ID}"}}"#),
        &MachineReadEnding::CancelledOrTimedOut {
            machine_id: MACHINE_ID.parse().unwrap(),
        },
    );
    assert_wire_refused::<MachineReadEnding>(
        &format!(r#"{{"kind":"success","address":{ADDRESS}}}"#),
        "address",
        "unknown field",
    );
    assert_wire_refused::<MachineReadEnding>(
        &unavailable.replace("machineId", "sessionId"),
        "sessionId",
        "unknown field",
    );
}

#[test]
fn the_reply_envelope_reads_each_kind_exactly() {
    let ok = format!(
        r#"{{"kind":"ok","address":{ADDRESS},"waitingPrompts":[],"body":{{"readiness":{{"kind":"savedNotLoaded","historyId":"01890f2e-7b4c-7cc0-98c4-000000000004","savedHead":"12"}}}}}}"#
    );
    assert_literal(
        &ok,
        &InspectResponse::Ok {
            address: address(),
            unreadable_waiting: None,
            waiting_prompts: Vec::new(),
            body: InspectBody {
                readiness: SessionReadiness::SavedNotLoaded {
                    history_id: super::HISTORY_ID.parse().unwrap(),
                    saved_head: 12.into(),
                },
            },
        },
    );
    // A waiting prompt is published with its id, version, order, state and preview (R58, R72).
    let waiting = r#"{"requestId":"01890f2e-7b4c-7cc0-98c4-000000000009","version":2,"order":1,"state":"paused","preview":{"text":"next","cut":false},"displayAlias":"row-7"}"#;
    let with_waiting = ok.replace(
        r#""waitingPrompts":[]"#,
        &format!(r#""waitingPrompts":[{waiting}]"#),
    );
    assert_literal(
        &with_waiting,
        &InspectResponse::Ok {
            address: address(),
            unreadable_waiting: None,
            waiting_prompts: vec![WaitingPromptSummary {
                reason: None,
                request_id: "01890f2e-7b4c-7cc0-98c4-000000000009".parse().unwrap(),
                version: 2.try_into().unwrap(),
                order: 1.try_into().unwrap(),
                state: WaitingPromptState::Paused,
                preview: switchboard_session_payloads::BoundedText::whole("next"),
                display_alias: Some("row-7".into()),
            }],
            body: InspectBody {
                readiness: SessionReadiness::SavedNotLoaded {
                    history_id: super::HISTORY_ID.parse().unwrap(),
                    saved_head: 12.into(),
                },
            },
        },
    );
    assert_wire_refused::<InspectResponse>(
        &ok.replace(r#""waitingPrompts":[]"#, r#""waitingPrompts":[{}]"#),
        "requestId",
        "missing field",
    );
    assert_wire_refused::<InspectResponse>(
        &with_waiting.replace(r#""version":2"#, r#""version":0"#),
        "integer `0`",
        "nonzero",
    );
    assert_wire_refused::<InspectResponse>(
        &ok.replace(r#""waitingPrompts":[],"#, ""),
        "waitingPrompts",
        "missing field",
    );

    let too_large = format!(
        r#"{{"kind":"targetError","address":{ADDRESS},"error":{{"kind":"itemTooLarge","neededBytes":70000}}}}"#
    );
    assert_literal(
        &too_large,
        &PageResponse::TargetError {
            address: address(),
            error: SessionTargetError::ItemTooLarge {
                needed_bytes: 70_000.try_into().unwrap(),
            },
        },
    );
    assert_wire_refused::<PageResponse>(&too_large.replace("70000", "0"), "integer `0`", "nonzero");
    assert_literal(
        &format!(r#"{{"kind":"targetError","address":{ADDRESS},"error":{{"kind":"hitExpired"}}}}"#),
        &PageResponse::TargetError {
            address: address(),
            error: SessionTargetError::HitExpired,
        },
    );

    // Required example (c): an availability failure before any session lookup.
    assert_literal(
        PRE_TARGET_UNAVAILABLE,
        &InspectResponse::PreTargetEnding {
            ending: MachineReadEnding::Unavailable {
                machine_id: MACHINE_ID.parse().unwrap(),
                reason: UnavailableReason::AuthorityUnavailable,
            },
        },
    );
    assert_wire_refused::<InspectResponse>(
        &PRE_TARGET_UNAVAILABLE.replace(r#""reason""#, &format!(r#""address":{ADDRESS},"reason""#)),
        "address",
        "unknown field",
    );
}

#[test]
fn a_refusal_is_the_same_bytes_for_every_session_targeted_call() {
    let refused = SessionReadEnding::Refused;
    let replies = [
        serde_json::to_string(&InspectResponse::Ending {
            ending: refused.clone(),
        })
        .unwrap(),
        serde_json::to_string(&PageResponse::Ending {
            ending: refused.clone(),
        })
        .unwrap(),
        serde_json::to_string(&WaitingApprovalsResponse::Ending {
            ending: refused.clone(),
        })
        .unwrap(),
        serde_json::to_string(&LoadResponse::Ending { ending: refused }).unwrap(),
    ];
    for reply in &replies {
        assert_eq!(reply, REFUSED_REPLY);
    }
    let decoded: SessionCallResponse<InspectBody> = serde_json::from_str(REFUSED_REPLY).unwrap();
    assert_eq!(
        decoded,
        InspectResponse::Ending {
            ending: SessionReadEnding::Refused
        }
    );
}
