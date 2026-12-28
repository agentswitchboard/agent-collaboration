use super::*;
use hegel::{TestCase, generators as gs};

/// 2030-01-01T00:00:00Z, on the 5-minute grid.
const BASE: i64 = 1_893_456_000_000;

fn at(millis: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(BASE + millis).unwrap()
}
const MINUTE: i64 = 60_000;
const WINDOW: i64 = 7 * 24 * 60 * MINUTE;

#[test]
fn an_aligned_delivery_cutoff_is_the_deadline_occurrence_without_extra_margin() {
    assert_eq!(direct_receipt_mark(at(0), at(0)).unwrap(), at(WINDOW));
}

#[test]
fn the_deadline_occurrence_is_the_first_grid_mark_at_or_after_cutoff() {
    let cases = [
        // (sent, accepted, deadline occurrence), in ms from BASE.
        (0, 0, WINDOW),
        (3 * MINUTE, 3 * MINUTE, WINDOW + 5 * MINUTE),
        (5 * MINUTE + 1, 5 * MINUTE + 1, WINDOW + 10 * MINUTE),
        (0, 4 * MINUTE, WINDOW),
        (0, WINDOW, WINDOW),
        (0, WINDOW + 5 * MINUTE, WINDOW + 5 * MINUTE),
        (10 * MINUTE, 0, WINDOW),
    ];
    for (sent, accepted, expected) in cases {
        assert_eq!(
            direct_receipt_mark(at(sent), at(accepted)).unwrap(),
            at(expected),
            "sent {sent} accepted {accepted}"
        );
    }
}

#[test]
fn the_window_closes_exactly_seven_days_after_the_clamped_send() {
    assert!(delivery_window_open(at(0), at(0), at(WINDOW - 1)));
    assert!(!delivery_window_open(at(0), at(0), at(WINDOW)));
    // A fast Mac clock cannot keep the window open longer.
    assert!(!delivery_window_open(at(10 * MINUTE), at(0), at(WINDOW)));
}

#[test]
fn the_still_waiting_mark_is_fifteen_minutes_after_the_clamped_send_on_the_grid() {
    let cases = [
        // (sent, accepted, still-waiting mark), in ms from BASE.
        (0, 0, Some(15 * MINUTE)),
        (1, 1, Some(20 * MINUTE)),
        (3 * MINUTE, 3 * MINUTE, Some(20 * MINUTE)),
        // A fast Mac clock cannot put the notice off.
        (10 * MINUTE, 0, Some(15 * MINUTE)),
        // A late admission owes the notice at once, as long as the window is open.
        (0, 60 * MINUTE, Some(15 * MINUTE)),
        // The last moment of the window still owes it; with no time left the
        // message is never offered, so it never waits.
        (0, WINDOW - 1, Some(15 * MINUTE)),
        (0, WINDOW, None),
        (0, 2 * WINDOW, None),
    ];
    for (sent, accepted, expected) in cases {
        assert_eq!(
            direct_still_waiting_mark(at(sent), at(accepted)),
            expected.map(at),
            "sent {sent} accepted {accepted}"
        );
    }
}

#[test]
fn system_expiry_uses_the_first_grid_mark_at_or_after_24_hours() {
    let day = 24 * 60 * MINUTE;
    assert_eq!(system_message_deadline(at(0)), Some(at(day)));
    assert_eq!(system_message_deadline(at(1)), Some(at(day + 5 * MINUTE)));
    assert_eq!(
        system_message_deadline(at(5 * MINUTE - 1)),
        Some(at(day + 5 * MINUTE))
    );
}

#[hegel::test]
fn the_deadline_occurrence_is_on_grid_within_one_step_of_the_cutoff(tc: TestCase) {
    let accepted = tc.draw(
        gs::integers::<i64>()
            .min_value(0)
            .max_value(10_000 * MINUTE),
    );
    let skew = tc.draw(
        gs::integers::<i64>()
            .min_value(-2 * WINDOW)
            .max_value(60 * MINUTE),
    );
    let sent = accepted + skew;

    let due = direct_receipt_mark(at(sent), at(accepted)).unwrap();

    let clamped = sent.clamp(accepted - WINDOW, accepted);
    let due_ms = due.timestamp_millis() - BASE;
    assert_eq!(due_ms.rem_euclid(5 * MINUTE), 0, "on the 5-minute grid");
    assert!(
        due_ms >= clamped + WINDOW,
        "never before the delivery cutoff"
    );
    assert!(
        due_ms < clamped + WINDOW + 5 * MINUTE,
        "within one grid step of cutoff"
    );
    assert!(
        !delivery_window_open(at(sent), at(accepted), due),
        "the window is closed at the deadline occurrence"
    );

    let notice = direct_still_waiting_mark(at(sent), at(accepted));
    if clamped + WINDOW <= accepted {
        assert_eq!(notice, None, "admitted with no time left, it never waits");
        return;
    }
    let notice = notice.unwrap();
    let notice_ms = notice.timestamp_millis() - BASE;
    assert!(is_due_grid_mark(notice), "on the 5-minute grid");
    assert!(
        (clamped + 15 * MINUTE..clamped + 20 * MINUTE).contains(&notice_ms),
        "within one grid step of fifteen minutes"
    );
    assert!(notice < due, "always before the deadline occurrence");
}
