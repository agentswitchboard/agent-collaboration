use super::{RunSummaryText, ScheduleRunOutcome};
#[test]
fn summaries_reject_unsafe_stored_text_and_truncate_turns_at_scalar_boundaries() {
    let raw = format!("\u{0000}{}\n\t✔", "a".repeat(4093));
    let summary = RunSummaryText::from_turn(&raw);
    assert_eq!(summary.as_str(), format!("{}\n\t", "a".repeat(4093)));
    assert!(RunSummaryText::try_from("a".repeat(4096)).is_ok());
    for invalid in ["b".repeat(4097), "bad\rtext".into(), "bad\u{007f}".into()] {
        assert!(
            serde_json::from_value::<ScheduleRunOutcome>(
                serde_json::json!({"kind":"turnFinished","runSummary":invalid})
            )
            .is_err()
        );
    }
    let old = serde_json::json!({"kind":"turnFinished"});
    let decoded: ScheduleRunOutcome = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), old);
}
