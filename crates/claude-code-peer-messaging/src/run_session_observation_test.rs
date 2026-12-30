use super::{ClaudeCodeSessionRegistry, ClaudeRunSessionObservation as Observation};
use serde_json::json;
use std::fs;

const SHOWN: &str = "Thu Jan  1 00:00:59 1970";

#[test]
fn observation_requires_the_exact_process_and_start_second() {
    let root = tempfile::tempdir().unwrap();
    let registry = ClaudeCodeSessionRegistry::new(root.path().to_owned());
    let file = root.path().join("40.json");
    let observe = || registry.observe_run_session(40, 59, |_, _| false);
    assert_eq!(observe(), Observation::NotFound);
    for bad in ["broken".to_owned(), " ".repeat(256 * 1024 + 1)] {
        fs::write(&file, bad).unwrap();
        assert_eq!(observe(), Observation::Unreadable);
    }
    let missing = Observation::MissingProcStart {
        session_id: Some("now".to_owned().try_into().unwrap()),
    };
    for (record, expected) in [
        (
            json!({"pid":41,"sessionId":"now","procStart":SHOWN}),
            Observation::PidMismatch,
        ),
        (
            json!({"pid":40,"sessionId":"","procStart":SHOWN}),
            Observation::Unreadable,
        ),
        (
            json!({"pid":40,"sessionId":"now","startedAt":59000}),
            missing.clone(),
        ),
        (
            json!({"pid":40,"sessionId":"now","procStart":null}),
            missing.clone(),
        ),
        (
            json!({"pid":40,"sessionId":"now","procStart":"invalid"}),
            missing,
        ),
        (
            json!({"pid":40,"sessionId":"now","procStart":"Thu Jan  1 00:00:58 1970"}),
            Observation::StaleStartTime {
                recorded_seconds: 58,
                expected_seconds: 59,
            },
        ),
        (
            json!({"pid":40,"sessionId":"now","procStart":SHOWN}),
            Observation::Matched {
                session_id: "now".to_owned().try_into().unwrap(),
                conflicting_live_pids: vec![],
            },
        ),
    ] {
        fs::write(&file, record.to_string()).unwrap();
        assert_eq!(observe(), expected);
    }
    let original = root.path().join("original");
    fs::rename(&file, &original).unwrap();
    std::os::unix::fs::symlink(original, file).unwrap();
    assert_eq!(observe(), Observation::Unreadable);
}

#[test]
fn only_live_siblings_naming_the_same_chat_conflict() {
    let root = tempfile::tempdir().unwrap();
    let registry = ClaudeCodeSessionRegistry::new(root.path().to_owned());
    for pid in 40..=45 {
        let session = if pid == 44 { "other" } else { "same" };
        let start = (pid != 43).then_some(SHOWN);
        let record = json!({"pid":pid,"sessionId":session,"procStart":start});
        fs::write(root.path().join(format!("{pid}.json")), record.to_string()).unwrap();
    }
    let result = registry.observe_run_session(40, 59, |pid, start| {
        assert_ne!(pid, 44);
        assert_eq!(start, (pid != 43).then_some(59));
        matches!(pid, 41 | 43)
    });
    assert_eq!(
        result,
        Observation::Matched {
            session_id: "same".to_owned().try_into().unwrap(),
            conflicting_live_pids: vec![41, 43]
        }
    );
}
