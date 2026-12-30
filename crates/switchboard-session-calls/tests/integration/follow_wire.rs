//! Follow starts, frames, ends and positions against hand-written literal JSON.

use super::{ADDRESS, HISTORY_ID, RUN_ID, address, assert_literal, assert_wire_refused};
use switchboard_session_calls::{
    AuthorizedSessionEnding, FollowEnd, FollowFrame, FollowRequest, FollowStart, FrameOrdinal,
    ReadContractVersion, SessionPosition, StartAgainReason,
};

const SAVED: &str = r#"{"kind":"savedHistory","historyId":"01890f2e-7b4c-7cc0-98c4-000000000004","event":"18446744073709551615"}"#;
const IN_MEMORY: &str = r#"{"kind":"inMemoryRun","routerRunId":"01890f2e-7b4c-7cc0-98c4-000000000003","event":"9007199254740993"}"#;
const ITEM: &str = r#"{"id":"item-a","turn":"turn-a","order":"0","firstSeenAtMs":1700000000000,"body":{"kind":"user","body":{"kind":"message","text":{"text":"go","cut":false},"sender":""}}}"#;

fn saved() -> SessionPosition {
    SessionPosition::SavedHistory {
        history_id: HISTORY_ID.parse().unwrap(),
        event: u64::MAX.into(),
    }
}

#[test]
fn a_position_is_either_saved_history_or_one_in_memory_run() {
    assert_literal(SAVED, &saved());
    assert_literal(
        IN_MEMORY,
        &SessionPosition::InMemoryRun {
            router_run_id: RUN_ID.parse().unwrap(),
            event: 9_007_199_254_740_993.into(),
        },
    );
    // A saved-history position cannot borrow the run that issued it, or the reverse.
    assert_wire_refused::<SessionPosition>(
        &SAVED.replace(
            r#""event""#,
            &format!(r#""routerRunId":"{RUN_ID}","event""#),
        ),
        "routerRunId",
        "unknown field",
    );
    assert_wire_refused::<SessionPosition>(
        &IN_MEMORY.replace(
            r#""event""#,
            &format!(r#""historyId":"{HISTORY_ID}","event""#),
        ),
        "historyId",
        "unknown field",
    );
    // A position travels as decimal text; a JSON number is refused with the reader's error.
    assert_wire_refused::<SessionPosition>(
        &SAVED.replace(r#""18446744073709551615""#, "18446744073709551615"),
        "expected a string",
        "invalid type",
    );
    // Inside a tagged variant the strict reader carries the value's typed error.
    assert_wire_refused::<SessionPosition>(
        &SAVED.replace("18446744073709551615", "18446744073709551616"),
        &switchboard_session_calls::DecimalPositionError::OutOfRange.to_string(),
        "exceeds the maximum u64",
    );
    assert_wire_refused::<SessionPosition>(
        &SAVED.replace("01890f2e-7b4c-7cc0", "01890f2e-7b4c-4cc0"),
        "HistoryId",
        "UUIDv7",
    );
}

#[test]
fn follow_starts_after_a_page_a_position_or_a_baseline() {
    for (start, expected) in [
        (
            format!(r#"{{"kind":"afterPage","historyId":"{HISTORY_ID}","asOf":"41"}}"#),
            FollowStart::AfterPage {
                history_id: HISTORY_ID.parse().unwrap(),
                as_of: 41.into(),
            },
        ),
        (
            format!(r#"{{"kind":"afterPosition","position":{SAVED}}}"#),
            FollowStart::AfterPosition { position: saved() },
        ),
        (
            r#"{"kind":"baselineAsOf","asOf":"41"}"#.to_owned(),
            FollowStart::BaselineAsOf {
                as_of: Some(41.into()),
            },
        ),
        (
            r#"{"kind":"baselineAsOf"}"#.to_owned(),
            FollowStart::BaselineAsOf { as_of: None },
        ),
    ] {
        let request = format!(
            r#"{{"address":{ADDRESS},"start":{start},"maxBytes":1048576,"readVersion":2}}"#
        );
        assert_literal(
            &request,
            &FollowRequest {
                side_lease_id: None,
                address: address(),
                start: expected,
                max_bytes: 1_048_576.try_into().unwrap(),
                read_version: ReadContractVersion::SERVED,
            },
        );
    }
    assert_wire_refused::<FollowStart>(
        r#"{"kind":"afterPage","asOf":"41"}"#,
        "historyId",
        "missing field",
    );
    assert_wire_refused::<FollowStart>(
        &format!(r#"{{"kind":"afterPosition","position":{SAVED},"asOf":"41"}}"#),
        "asOf",
        "unknown field",
    );
    assert_wire_refused::<FollowStart>(r#"{"kind":"fresh"}"#, "fresh", "unknown variant");
}

#[test]
fn a_follow_refusal_cannot_carry_a_position() {
    // Required example (a): an authorized success with no position offered.
    let ended = format!(
        r#"{{"kind":"ended","ending":{{"kind":"success","address":{ADDRESS}}},"lastPosition":null}}"#
    );
    assert_literal(
        &ended,
        &FollowEnd::Ended {
            ending: AuthorizedSessionEnding::Success { address: address() },
            last_position: None,
        },
    );
    let start_again = format!(
        r#"{{"kind":"ended","ending":{{"kind":"startAgain","address":{ADDRESS},"reason":"historyReplaced"}},"lastPosition":{SAVED}}}"#
    );
    assert_literal(
        &start_again,
        &FollowEnd::Ended {
            ending: AuthorizedSessionEnding::StartAgain {
                address: address(),
                reason: StartAgainReason::HistoryReplaced,
            },
            last_position: Some(saved()),
        },
    );
    assert_literal(r#"{"kind":"refused"}"#, &FollowEnd::Refused);

    // Required example (b): a refusal carrying a position is refused by the strict reader.
    assert_wire_refused::<FollowEnd>(
        &format!(r#"{{"kind":"refused","lastPosition":{SAVED}}}"#),
        "lastPosition",
        "unknown field",
    );
    assert_wire_refused::<FollowEnd>(
        &format!(r#"{{"kind":"refused","ending":{{"kind":"success","address":{ADDRESS}}}}}"#),
        "ending",
        "unknown field",
    );
    assert_wire_refused::<FollowEnd>(
        r#"{"kind":"ended","ending":{"kind":"refused"},"lastPosition":null}"#,
        "refused",
        "unknown variant",
    );
}

#[test]
fn follow_frames_are_numbered_and_closed() {
    let event = format!(
        r#"{{"kind":"event","ordinal":1,"position":{SAVED},"record":{{"formatVersion":1,"encoding":"plainJson","requestId":"","payload":{{"kind":"item","item":{ITEM}}}}}}}"#
    );
    let decoded: FollowFrame = serde_json::from_str(&event).unwrap();
    assert_eq!(serde_json::to_string(&decoded).unwrap(), event);
    let FollowFrame::Event {
        ordinal, position, ..
    } = &decoded
    else {
        panic!("an event frame must read as an event: {decoded:?}")
    };
    assert_eq!((*ordinal, position), (FrameOrdinal::FIRST, &saved()));

    let baseline = format!(
        r#"{{"kind":"baseline","ordinal":1,"historyId":"{HISTORY_ID}","asOf":"41","items":[{ITEM}]}}"#
    );
    let decoded: FollowFrame = serde_json::from_str(&baseline).unwrap();
    assert_eq!(serde_json::to_string(&decoded).unwrap(), baseline);

    let open_text = r#"{"kind":"openText","ordinal":2,"itemId":"item-b","partId":"part-1","partRevision":3,"text":{"text":"Hel","cut":false}}"#;
    let decoded: FollowFrame = serde_json::from_str(open_text).unwrap();
    assert_eq!(serde_json::to_string(&decoded).unwrap(), open_text);
    let addition = r#"{"kind":"textAddition","ordinal":3,"itemId":"item-b","partId":"part-1","partRevision":3,"fromByte":3,"text":"lo"}"#;
    let decoded: FollowFrame = serde_json::from_str(addition).unwrap();
    assert_eq!(serde_json::to_string(&decoded).unwrap(), addition);

    let end = r#"{"kind":"end","ordinal":4,"end":{"kind":"refused"}}"#;
    assert_literal(
        end,
        &FollowFrame::End {
            ordinal: FrameOrdinal::try_from(4).unwrap(),
            end: FollowEnd::Refused,
        },
    );
    assert_wire_refused::<FollowFrame>(
        &end.replace(r#""ordinal":4"#, r#""ordinal":0"#),
        "ordinal",
        "positive",
    );
    assert_wire_refused::<FollowFrame>(
        r#"{"kind":"end","ordinal":4,"end":{"kind":"refused","lastPosition":null}}"#,
        "lastPosition",
        "unknown field",
    );
    assert_wire_refused::<FollowFrame>(
        &addition.replace(r#""fromByte":3,"#, ""),
        "fromByte",
        "missing field",
    );
    assert_wire_refused::<FollowFrame>(
        r#"{"kind":"marker","ordinal":5}"#,
        "marker",
        "unknown variant",
    );
}
