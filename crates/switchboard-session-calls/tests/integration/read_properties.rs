//! Properties over generated read-call values: exact round trips, constructors that agree with
//! the wire reader, and refusals that admit no extra field.

use hegel::generators as gs;
use switchboard_session_calls::{
    FollowEnd, ReadContractVersion, ReadContractVersionError, SearchWords, SearchWordsError,
    SessionPosition, SessionReadEnding,
};

use super::{HISTORY_ID, RUN_ID};

#[hegel::test(test_cases = 300)]
fn every_position_round_trips_with_its_exact_event_number(case: hegel::TestCase) {
    let event = case.draw(gs::integers::<u64>());
    let saved = case.draw(gs::sampled_from(&[true, false]));
    let position = if saved {
        SessionPosition::SavedHistory {
            history_id: HISTORY_ID.parse().unwrap(),
            event: event.into(),
        }
    } else {
        SessionPosition::InMemoryRun {
            router_run_id: RUN_ID.parse().unwrap(),
            event: event.into(),
        }
    };
    let wire = serde_json::to_string(&position).unwrap();
    assert!(
        wire.contains(&format!(r#""event":"{event}""#)),
        "the event number travels as exact decimal text: {wire}"
    );
    assert_eq!(
        serde_json::from_str::<SessionPosition>(&wire).unwrap(),
        position
    );
}

#[hegel::test(test_cases = 300)]
fn a_refusal_with_any_extra_field_is_refused(case: hegel::TestCase) {
    let names = [
        "address",
        "reason",
        "lastPosition",
        "sessionId",
        "machineId",
        "attachmentGeneration",
        "exists",
        "kind2",
    ];
    let values = ["null", "false", "0", r#""x""#, "{}", "[]"];
    let field = case.draw(gs::sampled_from(&names));
    let value = case.draw(gs::sampled_from(&values));
    let wire = format!(r#"{{"kind":"refused","{field}":{value}}}"#);
    assert!(
        serde_json::from_str::<SessionReadEnding>(&wire).is_err(),
        "{wire}"
    );
    assert!(serde_json::from_str::<FollowEnd>(&wire).is_err(), "{wire}");
    assert_eq!(
        serde_json::to_string(&SessionReadEnding::Refused).unwrap(),
        r#"{"kind":"refused"}"#
    );
}

#[hegel::test(test_cases = 300)]
fn the_read_version_constructor_agrees_with_the_wire_reader(case: hegel::TestCase) {
    let value = case.draw(gs::integers::<u64>().max_value(u64::from(u32::MAX) + 2));
    let constructed = ReadContractVersion::try_from(value);
    let expected = match value {
        0 => Err(ReadContractVersionError::Zero),
        1..=0xFFFF_FFFF => Ok(value),
        _ => Err(ReadContractVersionError::OutOfRange),
    };
    assert_eq!(
        constructed.map(|version| u64::from(version.get())),
        expected
    );
    let read = serde_json::from_str::<ReadContractVersion>(&value.to_string());
    assert_eq!(read.ok(), constructed.ok());
}

#[hegel::test(test_cases = 300)]
fn search_words_are_bounded_by_utf8_bytes(case: hegel::TestCase) {
    let letters = ['a', 'é', '中', '\0', ' '];
    let length = case.draw(gs::integers::<u16>().max_value(1500));
    let letter = case.draw(gs::sampled_from(&letters));
    let text: String = std::iter::repeat_n(letter, usize::from(length)).collect();
    let expected = if text.is_empty() {
        Err(SearchWordsError::Empty)
    } else if text.len() > 4096 {
        Err(SearchWordsError::TooLong)
    } else if text.contains('\0') {
        Err(SearchWordsError::Nul)
    } else {
        Ok(text.clone())
    };
    assert_eq!(
        text.parse::<SearchWords>().map(String::from),
        expected,
        "{} bytes of {letter:?}",
        text.len()
    );
}
