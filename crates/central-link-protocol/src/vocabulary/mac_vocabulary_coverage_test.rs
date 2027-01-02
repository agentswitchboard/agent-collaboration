use super::*;
#[test]
fn stored_schema_diffs_are_covered_by_samples() {
    let ids = SampleIds::fixed();
    let sample_values: Vec<(&'static str, Value)> = (0..TOTAL_VARIANTS)
        .filter_map(|variant| {
            let (label, frame) = sample_frame_with_ids(&ids, variant);
            let text = encode_text(&frame, FrameDirection::ToRouter).unwrap();
            if text == "pong" {
                return None;
            }
            let value: Value = serde_json::from_str(&text).unwrap();
            Some((label, value))
        })
        .collect();

    for number in 1..=MacVocabulary::CURRENT.number() {
        let prev = load_schema(number - 1);
        let curr = load_schema(number);
        let added = schema_diff::diff_added_entries(&prev, &curr);
        if number == 1 {
            let expected: Vec<String> = vec![
                "CentralMailRefusal:const:recipientSessionClosed".to_owned(),
                "MacCentralCallReply:const:closeSession".to_owned(),
                "MacCentralCallReply:const:listClosedMachineSessions".to_owned(),
                "MacCentralCallReply:const:reopenSession".to_owned(),
                "MessageRefusal:enum:sessionClosed".to_owned(),
                "MissedReason:enum:sessionClosed".to_owned(),
                "ScheduleErrorCode:enum:recipientSessionClosed".to_owned(),
                "WakeErrorCode:enum:recipientSessionClosed".to_owned(),
            ];
            let actual: Vec<String> = added.iter().map(schema_diff::AddedEntry::label).collect();
            assert_eq!(
                actual, expected,
                "schema diff (0 -> 1) must find exactly the five words and three answers"
            );
        }

        let mut missing = Vec::new();
        for entry in &added {
            let pruned = schema_diff::prune_entry(&curr, entry);
            let validator = jsonschema::validator_for(&pruned).unwrap_or_else(|error| {
                panic!(
                    "failed to compile pruned schema for {}: {error}",
                    entry.label()
                )
            });
            let covered = sample_values
                .iter()
                .any(|(_, value)| !validator.is_valid(value));
            if !covered {
                missing.push(entry.label());
            }
        }
        assert!(
            missing.is_empty(),
            "schema {number} added entries with no covering sample in mac_vocabulary_downgrade_samples_test.rs: {missing:?}"
        );
    }
}
