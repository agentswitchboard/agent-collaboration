use super::*;
use central_engine_test_support::reach::ReachTracker;
use hegel::generators as gs;

const VALID_ID: &str = "019f0000-0000-7000-8000-000000000042";
const TIME: &str = "2030-01-01T00:00:00.000Z";

/// One stored column: a value the decoder must accept, or one it must refuse.
fn pick<'a>(case: &hegel::TestCase, valid: &[&'a str], invalid: &[&'a str]) -> (&'a str, bool) {
    let index = case.draw(gs::integers::<usize>().max_value(valid.len() + invalid.len() - 1));
    match valid.get(index) {
        Some(value) => (value, true),
        None => (invalid[index - valid.len()], false),
    }
}

#[hegel::test(test_cases = 500)]
fn a_stored_row_decodes_exactly_when_every_column_is_valid(case: hegel::TestCase) {
    // Arrange: each column is drawn valid or invalid, independently.
    let (scope_kind, kind_ok) = pick(
        &case,
        &["org", "workspace", "machine", "session"],
        &["Org", "", "entity", "workspaces"],
    );
    let (scope_id, scope_id_ok) = pick(&case, &[VALID_ID], &["not-an-id", ""]);
    let (harness_kind, harness_ok) = pick(
        &case,
        &["codex", "claude", "cursor", "antigravity"],
        &["Antigravity", "Claude", ""],
    );
    let (override_id, override_ok) = pick(
        &case,
        &[VALID_ID],
        &[
            "01890f2e-7b4c-4cc0-98c4-000000000001",
            // A UUIDv7 with the NCS variant nibble.
            "019f0000-0000-7000-0000-000000000042",
            "x",
        ],
    );
    let (created_at, created_ok) = pick(
        &case,
        &[TIME],
        &[
            "yesterday",
            "2030-01-01T00:00:00Z",
            "2030-01-01T00:00:00.000+00:00",
            "2263-01-01T00:00:00.000Z",
        ],
    );
    // Every valid creation time is TIME, so an earlier update time is out of order.
    let (updated_at, updated_ok) = pick(
        &case,
        &[TIME, "2030-01-01T00:00:01.000Z"],
        &[
            "2029-12-31T23:59:59.999Z",
            "2030-01-01T00:00:01Z",
            "2263-01-01T00:00:00.000Z",
        ],
    );
    let enabled = case.draw(gs::integers::<i64>().min_value(-1).max_value(2));
    let draw_number = |case: &hegel::TestCase| {
        if case.draw(gs::integers::<u8>().max_value(3)) == 0 {
            None
        } else {
            Some(case.draw(gs::integers::<i64>().min_value(-2).max_value(2_000)))
        }
    };
    let every_minutes = draw_number(&case);
    let for_hours = draw_number(&case);
    let max_pings = draw_number(&case);
    let cadence_ok = match (enabled, every_minutes, for_hours, max_pings) {
        (0, None, None, None) => true,
        (1, Some(minutes), Some(hours), Some(pings)) => {
            (1..=1_440).contains(&minutes)
                && (1..=168).contains(&hours)
                && (1..=1000).contains(&pings)
        }
        _ => false,
    };
    let row = StoredKeepWarmRow {
        override_id: override_id.to_owned(),
        scope_kind: scope_kind.to_owned(),
        scope_id: scope_id.to_owned(),
        harness_kind: harness_kind.to_owned(),
        enabled,
        every_minutes,
        for_hours,
        max_pings,
        created_at: created_at.to_owned(),
        updated_at: updated_at.to_owned(),
    };

    // Act
    let decoded = row.clone().decode();

    // Assert: valid exactly when every column is, and a valid row re-encodes
    // to the columns it came from.
    let valid = kind_ok
        && scope_id_ok
        && harness_ok
        && override_ok
        && created_ok
        && updated_ok
        && cadence_ok;
    match decoded {
        Ok(decoded) => {
            assert!(valid, "accepted a corrupt row: {row:?}");
            assert_eq!(scope_kind_tag(&decoded.scope), row.scope_kind);
            assert_eq!(decoded.scope.id_text(), row.scope_id);
            assert_eq!(harness_tag(&decoded.harness), row.harness_kind);
            assert_eq!(decoded.model, None, "a harness-wide row has no model");
            assert_eq!(
                policy_columns(decoded.policy),
                (row.enabled, row.every_minutes, row.for_hours, row.max_pings)
            );
            assert_eq!(decoded.override_id.as_str(), row.override_id);
            assert_eq!(format_utc_millis(decoded.created_at), row.created_at);
            assert_eq!(format_utc_millis(decoded.updated_at), row.updated_at);
        }
        Err(StoreFailure::Corrupt { .. }) => assert!(!valid, "refused a valid row: {row:?}"),
        Err(other) => panic!("a decode failure must be corrupt, got {other:?}"),
    }
}

#[test]
fn a_stored_model_row_decodes_only_at_a_broader_scope_with_a_normalized_key() {
    let mut reach = ReachTracker::new(&[
        "accepted at a broader scope with a normalized key",
        "refused at session scope",
        "refused with an unknown scope tag",
        "refused with an unnormalized key",
    ]);
    hegel::Hegel::new(|case| stored_model_row_decodes(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(400))
        .run();
    eprintln!("keep-warm stored model row reach: {reach:?}");
    reach.assert_all_reached();
}

fn stored_model_row_decodes(case: &hegel::TestCase, reach: &mut ReachTracker) {
    // Arrange: scope kind and model key drawn valid or invalid; the shared
    // columns are valid so the two new rules are what decides.
    let (scope_kind, kind_ok) = pick(
        case,
        &["org", "workspace", "machine"],
        &["session", "Org", ""],
    );
    let (model_key, model_ok) = pick(
        case,
        &["claude-opus-4.5", "gpt-5", "composer-1"],
        &["", "GPT-5", " gpt-5", "gpt 5"],
    );
    let enabled = case.draw(gs::booleans());
    let row = model_rows::StoredKeepWarmModelRow {
        override_id: VALID_ID.to_owned(),
        scope_kind: scope_kind.to_owned(),
        scope_id: VALID_ID.to_owned(),
        harness_kind: "cursor".to_owned(),
        model_key: model_key.to_owned(),
        enabled: i64::from(enabled),
        every_minutes: enabled.then_some(20),
        for_hours: enabled.then_some(2),
        max_pings: enabled.then_some(2),
        created_at: TIME.to_owned(),
        updated_at: TIME.to_owned(),
    };

    // Act
    let decoded = row.clone().decode();

    // Assert
    match decoded {
        Ok(decoded) => {
            assert!(kind_ok && model_ok, "accepted a corrupt model row: {row:?}");
            assert_eq!(scope_kind_tag(&decoded.scope), row.scope_kind);
            assert_eq!(
                decoded.model.as_ref().map(KeepWarmModelKey::as_str),
                Some(model_key)
            );
            reach.mark("accepted at a broader scope with a normalized key");
        }
        Err(StoreFailure::Corrupt { .. }) => {
            assert!(!(kind_ok && model_ok), "refused a valid model row: {row:?}");
            if scope_kind == "session" {
                reach.mark("refused at session scope");
            } else if !kind_ok {
                reach.mark("refused with an unknown scope tag");
            }
            if !model_ok {
                reach.mark("refused with an unnormalized key");
            }
        }
        Err(other) => panic!("a decode failure must be corrupt, got {other:?}"),
    }
}

#[test]
fn a_stored_toggle_is_on_or_off_and_nothing_else() {
    for (enabled, expected) in [(0, Some(false)), (1, Some(true)), (2, None), (-1, None)] {
        let row = toggle_rows::StoredKeepWarmToggleRow {
            session_id: VALID_ID.to_owned(),
            enabled,
            created_at: TIME.to_owned(),
            updated_at: TIME.to_owned(),
        };
        match (row.decode(), expected) {
            (Ok(toggle), Some(expected)) => assert_eq!(toggle.enabled, expected),
            (Err(StoreFailure::Corrupt { .. }), None) => {}
            (outcome, expected) => panic!("enabled={enabled}: {outcome:?} vs {expected:?}"),
        }
    }
}
