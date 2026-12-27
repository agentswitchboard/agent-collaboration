use super::{ancestry, parse_start_ms};

#[test]
fn ps_utc_start_accepts_padded_days_and_rejects_inconsistent_dates() {
    assert_eq!(
        parse_start_ms("Wed Dec  2 04:05:06 2026\n"),
        Some(1_796_184_306_000)
    );
    assert_eq!(
        parse_start_ms("Tue Dec 22 09:15:00 2026"),
        Some(1_797_930_900_000)
    );
    for malformed in [
        "",
        "Tue Dec  2 04:05:06 2026",
        "Tue Dec 22 09:15:00",
        "Tue Dec 22 25:15:00 2026",
        "Tue Dec 22 09:15:00 2026 extra",
    ] {
        assert_eq!(parse_start_ms(malformed), None, "{malformed:?}");
    }
}

#[test]
fn ancestry_starts_with_the_caller_and_ends_before_the_first_process() {
    let table = "    1     0\n   40     1\n   41    40\n   50    41\n   60     1\n";
    assert_eq!(ancestry(50, table), [50, 41, 40]);
    assert_eq!(ancestry(40, table), [40]);
    for stranger in [-1, 0, 1, 99] {
        assert!(ancestry(stranger, table).is_empty(), "{stranger}");
    }
}

#[test]
fn ancestry_survives_missing_parents_circles_and_unreadable_lines() {
    assert_eq!(ancestry(50, "50 41"), [50]);
    assert_eq!(ancestry(50, "50 49\n49 50"), [50, 49]);
    assert_eq!(ancestry(50, "PID PPID\n50\nx 1\n50 40\n40 1"), [50, 40]);
    assert!(ancestry(50, "").is_empty());
}
