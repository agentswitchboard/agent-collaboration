#![forbid(unsafe_code)]

use super::*;
use futures_util::FutureExt as _;

fn session(name: &str) -> SessionRef {
    serde_json::from_value(serde_json::json!({
        "endpoint": {"endpointId": "claude-local", "serviceId": "019abcde-f001-7a23-8b45-6789abcdef20"},
        "sessionId": name,
    }))
    .unwrap()
}

fn its_turn(place: &mut PlaceInLine) -> bool {
    place.turn().now_or_never().is_some()
}

#[test]
fn prompts_of_one_session_go_one_behind_the_other_and_another_session_does_not_wait() {
    let line = PromptsBeforeLoad::default();
    let one = session("one");
    let mut first = line.join(&one);
    let mut second = line.join(&one);
    let mut third = line.join(&one);
    let mut elsewhere = line.join(&session("two"));

    assert!(its_turn(&mut first));
    assert!(its_turn(&mut elsewhere));
    assert!(!its_turn(&mut second));
    drop(first);
    assert!(its_turn(&mut second));
    assert!(!its_turn(&mut third));
    assert!(line.someone_waits(&one));
    drop(second);
    assert!(its_turn(&mut third));
    drop(third);
    assert!(!line.someone_waits(&one));
    let mut later = line.join(&one);
    assert!(its_turn(&mut later));
}

/// A cancel and the end of the load meet at one place: exactly one of them has the prompt.
#[test]
fn a_cancel_and_the_end_of_a_load_never_both_take_the_prompt() {
    let live = LiveOperation::pending();
    assert!(!live.cancel_session_load(), "it waits for no load");
    for cancel_first in [true, false] {
        let cancelled = live.wait_for_session_load();
        assert!(live.waits_for_session_load());
        if cancel_first {
            assert!(live.cancel_session_load());
            assert!(!live.end_session_load());
        } else {
            assert!(live.end_session_load());
            assert!(!live.cancel_session_load());
        }
        assert_eq!(cancelled.is_cancelled(), cancel_first);
        assert!(!live.waits_for_session_load());
    }
}
