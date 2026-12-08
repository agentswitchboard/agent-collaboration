use super::SessionAdmissionDetail;
use crate::HarnessKind;
use serde_json::json;

const MACHINE: &str = "01890f2e-7b4c-7cc0-98c4-0000000000f2";
const ENROLLMENT: &str = "01890f2e-7b4c-7cc0-98c4-0000000000f3";

fn stored(consumed_at: serde_json::Value) -> String {
    json!({
        "machineId": MACHINE,
        "enrollmentId": ENROLLMENT,
        "agentSessionId": "chat-1",
        "harness": "claude",
        "consumedAt": consumed_at,
    })
    .to_string()
}

#[test]
fn a_stored_detail_round_trips_and_names_exactly_one_chat() {
    let detail = SessionAdmissionDetail::from_stored(&stored(json!(null))).unwrap();
    assert_eq!(detail.consumed_at, None);
    let again = SessionAdmissionDetail::from_stored(&detail.to_stored().unwrap()).unwrap();
    assert_eq!(again, detail);
    let machine = MACHINE.parse().unwrap();
    let enrollment = ENROLLMENT.to_owned().try_into().unwrap();
    let chat = "chat-1".parse().unwrap();
    assert!(detail.admits(&machine, &enrollment, &chat, &HarnessKind::Claude));
    assert!(!detail.admits(&machine, &enrollment, &chat, &HarnessKind::Codex));
    let other_chat = "chat-2".parse().unwrap();
    assert!(!detail.admits(&machine, &enrollment, &other_chat, &HarnessKind::Claude));
    // Another Mac, or this Mac under another enrollment, is never admitted by it.
    let other_machine = "01890f2e-7b4c-7cc0-98c4-0000000000f4".parse().unwrap();
    assert!(!detail.admits(&other_machine, &enrollment, &chat, &HarnessKind::Claude));
    let other_enrollment = "01890f2e-7b4c-7cc0-98c4-0000000000f5"
        .to_owned()
        .try_into()
        .unwrap();
    assert!(!detail.admits(&machine, &other_enrollment, &chat, &HarnessKind::Claude));

    let used = SessionAdmissionDetail::from_stored(&stored(json!("2026-12-07T10:00:00Z"))).unwrap();
    assert!(used.consumed_at.is_some());
}

/// A missing `consumedAt`, an unknown field, or a misspelled value is damage.
#[test]
fn damaged_details_are_refused() {
    let mut missing = serde_json::from_str::<serde_json::Value>(&stored(json!(null))).unwrap();
    missing.as_object_mut().unwrap().remove("consumedAt");
    let mut extra = serde_json::from_str::<serde_json::Value>(&stored(json!(null))).unwrap();
    extra["note"] = json!("hi");
    let mut wrong_harness =
        serde_json::from_str::<serde_json::Value>(&stored(json!(null))).unwrap();
    wrong_harness["harness"] = json!("Claude");
    for damaged in [missing, extra, wrong_harness] {
        assert!(
            SessionAdmissionDetail::from_stored(&damaged.to_string()).is_err(),
            "{damaged}"
        );
    }
    assert!(SessionAdmissionDetail::from_stored("not json").is_err());
}
