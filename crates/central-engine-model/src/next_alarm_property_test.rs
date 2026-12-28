use super::*;
use hegel::{TestCase, generators as gs};

#[hegel::test]
fn alarm_properties_cover_supplied_times_and_every_pending_combination(case: TestCase) {
    let draw_time = || {
        EngineTime::from_timestamp_millis(
            case.draw(
                gs::integers::<i64>()
                    .min_value(-MAX_ALARM_UNIX_MILLIS)
                    .max_value(MAX_ALARM_UNIX_MILLIS),
            ),
        )
        .unwrap()
    };
    let optional_time = || case.draw(gs::booleans()).then(draw_time);
    let grid = case.draw(gs::booleans()).then(|| {
        let mark = case.draw(
            gs::integers::<i64>()
                .min_value((-MAX_ALARM_UNIX_MILLIS).div_euclid(300_000) + 1)
                .max_value(MAX_ALARM_UNIX_MILLIS.div_euclid(300_000)),
        );
        EngineTime::from_timestamp_millis(mark * 300_000).unwrap()
    });
    let due = if case.draw(gs::booleans()) {
        grid
    } else {
        optional_time()
    };
    let inputs = AlarmInputs {
        now: draw_time(),
        earliest_on_grid_due: due,
    };
    let next_mark_ms = (inputs.now.timestamp_millis().div_euclid(300_000) + 1) * 300_000;
    let expected = match due {
        None => AlarmDecision::Clear,
        Some(at) if at > inputs.now => AlarmDecision::SetAt(at),
        Some(_) if next_mark_ms > MAX_ALARM_UNIX_MILLIS => AlarmDecision::Unpublishable,
        Some(_) => AlarmDecision::SetAt(EngineTime::from_timestamp_millis(next_mark_ms).unwrap()),
    };
    let decision = next_alarm(&inputs, &DueBatchPolicy::DEFAULT);
    assert_eq!(decision, expected);
    assert_eq!(decision, next_alarm(&inputs, &DueBatchPolicy::DEFAULT));
}
