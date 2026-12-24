use super::*;
use hegel::generators as gs;

#[test]
fn utc_and_fractional_timestamps_match_known_unix_milliseconds() {
    for (text, expected) in [
        ("1970-01-01T00:00:00Z", 0),
        ("1970-01-01T00:03:20.100Z", 200_100),
        ("2026-12-12T21:52:32Z", 1_797_112_352_000),
        ("2030-01-01T00:00:00Z", 1_893_456_000_000),
        ("2030-01-01t00:00:00.5z", 1_893_456_000_500),
        ("2030-01-01T00:00:00.123456789Z", 1_893_456_000_123),
        ("1969-12-31T23:59:59Z", -1_000),
        ("0000-03-01T00:00:00Z", -62_162_035_200_000),
        ("2016-12-31T23:59:60Z", 1_483_228_800_000),
    ] {
        assert_eq!(parse_rfc3339_unix_ms(text).unwrap(), expected, "{text}");
    }
}

#[test]
fn positive_offsets_are_subtracted_and_negative_offsets_added() {
    let utc = parse_rfc3339_unix_ms("2030-01-01T00:00:00Z").unwrap();
    assert_eq!(
        parse_rfc3339_unix_ms("2030-01-01T05:30:00+05:30").unwrap(),
        utc
    );
    assert_eq!(
        parse_rfc3339_unix_ms("2029-12-31T16:00:00-08:00").unwrap(),
        utc
    );
    assert_eq!(
        parse_rfc3339_unix_ms("2030-01-01T00:00:00+00:00").unwrap(),
        utc
    );
    assert_eq!(
        parse_rfc3339_unix_ms("2030-01-01T00:00:00-00:00").unwrap(),
        utc
    );
}

#[test]
fn gregorian_leap_years_are_enforced() {
    for valid in [
        "2000-02-29T00:00:00Z",
        "2024-02-29T00:00:00Z",
        "1600-02-29T00:00:00Z",
    ] {
        assert!(parse_rfc3339_unix_ms(valid).is_ok(), "{valid}");
    }
    for invalid in [
        "2100-02-29T00:00:00Z",
        "1900-02-29T00:00:00Z",
        "2023-02-29T00:00:00Z",
        "2024-02-30T00:00:00Z",
        "2024-04-31T00:00:00Z",
    ] {
        assert!(
            matches!(parse_rfc3339_unix_ms(invalid), Err(Error::InvalidTimestamp)),
            "{invalid}"
        );
    }
    assert_eq!(
        parse_rfc3339_unix_ms("2024-03-01T00:00:00Z").unwrap()
            - parse_rfc3339_unix_ms("2024-02-28T00:00:00Z").unwrap(),
        2 * 86_400_000
    );
    assert_eq!(
        parse_rfc3339_unix_ms("2100-03-01T00:00:00Z").unwrap()
            - parse_rfc3339_unix_ms("2100-02-28T00:00:00Z").unwrap(),
        86_400_000
    );
}

#[test]
fn malformed_timestamps_are_refused() {
    for bad in [
        "",
        "tomorrow",
        "2030-01-01",
        "2030-01-01T00:00:00",
        "2030-01-01 00:00:00Z",
        "2030-1-01T00:00:00Z",
        "2030-13-01T00:00:00Z",
        "2030-00-01T00:00:00Z",
        "2030-01-00T00:00:00Z",
        "2030-01-01T24:00:00Z",
        "2030-01-01T00:60:00Z",
        "2030-01-01T00:00:61Z",
        "2030-01-01T00:00:00.Z",
        "2030-01-01T00:00:00+24:00",
        "2030-01-01T00:00:00+05:60",
        "2030-01-01T00:00:00+0530",
        "2030-01-01T00:00:00Zjunk",
        "+2030-01-01T00:00:00Z",
        "２030-01-01T00:00:00Z",
    ] {
        assert!(
            matches!(parse_rfc3339_unix_ms(bad), Err(Error::InvalidTimestamp)),
            "{bad}"
        );
    }
}

/// An independent oracle: count days by walking whole years and months.
fn oracle_ms(year: u32, month: u32, day: u32, seconds: u32, offset_minutes: i64) -> i64 {
    let mut days: i64 = 0;
    for y in 1970..year {
        days += if is_leap_year(y) { 366 } else { 365 };
    }
    for m in 1..month {
        days += i64::from(super::days_in_month(year, m));
    }
    days += i64::from(day) - 1;
    (days * 86_400 + i64::from(seconds) - offset_minutes * 60) * 1_000
}

#[test]
fn generated_timestamps_agree_with_a_walking_oracle() {
    hegel::Hegel::new(|case| {
        let year = case.draw(gs::integers::<u32>().min_value(1970).max_value(2400));
        let month = case.draw(gs::integers::<u32>().min_value(1).max_value(12));
        let day = case.draw(
            gs::integers::<u32>()
                .min_value(1)
                .max_value(super::days_in_month(year, month)),
        );
        let seconds = case.draw(gs::integers::<u32>().max_value(86_399));
        let offset = case.draw(gs::integers::<i64>().min_value(-1_439).max_value(1_439));
        let sign = if offset < 0 { '-' } else { '+' };
        let text = format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}{sign}{:02}:{:02}",
            seconds / 3_600,
            seconds / 60 % 60,
            seconds % 60,
            offset.abs() / 60,
            offset.abs() % 60,
        );
        assert_eq!(
            parse_rfc3339_unix_ms(&text).unwrap(),
            oracle_ms(year, month, day, seconds, offset),
            "{text}"
        );
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
}
