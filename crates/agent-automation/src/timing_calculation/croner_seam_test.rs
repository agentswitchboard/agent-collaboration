//! The seam carries an instant across both jiff lines unchanged, on the DST edges.
use super::{
    TimingError, from_croner, next_occurrence, saturating_nanos, timestamp, to_croner, utc,
};
use chrono::{DateTime, Utc};

#[cfg(test)]
fn instant(text: &str) -> jiff::Timestamp {
    text.parse().unwrap()
}

#[cfg(test)]
fn utc_instant(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text).unwrap().to_utc()
}

#[test]
fn an_instant_crosses_the_seam_both_ways_unchanged_on_each_dst_edge() {
    // The last nanosecond before Toronto's 2026 spring gap, the gap's end, the
    // first 01:30 of the fall overlap and the repeated one.
    for text in [
        "2026-03-08T06:59:59.999999999Z",
        "2026-03-08T07:00:00Z",
        "2026-11-01T05:30:00Z",
        "2026-11-01T06:30:00.000000001Z",
    ] {
        let at = instant(text);

        let round_trip = from_croner(to_croner(at).unwrap()).unwrap();

        assert_eq!(round_trip, at, "{text} changed crossing the seam");
    }
}

#[test]
fn a_cron_across_the_seam_answers_on_both_dst_edges() {
    // Spring: 02:30 does not exist on March 8; it fires as the gap ends, 03:00 EDT.
    let spring = next_occurrence(
        "30 2 * * *",
        utc_instant("2026-03-08T05:00:00Z"),
        "America/Toronto",
    );
    // Fall: from inside the first 01:30, the repeated one is not a new day's run.
    let fall = next_occurrence(
        "30 1 * * *",
        utc_instant("2026-11-01T05:30:00Z"),
        "America/Toronto",
    );

    assert_eq!(spring.unwrap(), utc_instant("2026-03-08T07:00:00Z"));
    assert_eq!(fall.unwrap(), utc_instant("2026-11-02T06:30:00Z"));
}

#[test]
fn an_unknown_or_miscased_zone_name_is_refused_at_the_seam() {
    for zone in ["Etc/Unknown", "america/toronto", "AMERICA/TORONTO"] {
        let refused = next_occurrence("0 9 * * *", utc_instant("2026-03-08T00:00:00Z"), zone);

        assert!(
            matches!(refused, Err(TimingError::InvalidTimezone)),
            "{zone}: {refused:?}"
        );
    }
}

#[test]
fn an_alias_spelled_as_the_database_spells_it_is_accepted() {
    // Canada/Eastern is a link to America/Toronto in the embedded database.
    let alias = next_occurrence(
        "30 2 * * *",
        utc_instant("2026-03-08T05:00:00Z"),
        "Canada/Eastern",
    );

    assert_eq!(alias.unwrap(), utc_instant("2026-03-08T07:00:00Z"));
}

#[test]
fn nanoseconds_below_a_second_pass_and_a_leap_second_saturates_at_the_last_nanosecond() {
    for (nanos, expected) in [
        (0, 0),
        (999_999_999, 999_999_999),
        (1_000_000_000, 999_999_999),
        (1_500_000_000, 999_999_999),
        (u32::MAX, 999_999_999),
    ] {
        assert_eq!(saturating_nanos(nanos), expected, "{nanos}");
    }
}

#[test]
fn a_chrono_leap_second_becomes_the_last_nanosecond_of_its_second() {
    // 2016-12-31T23:59:60.5Z, the leap second chrono writes as second 59 plus
    // 1.5 billion nanoseconds; jiff has no leap seconds.
    let leap = DateTime::from_timestamp(1_483_228_799, 1_500_000_000).unwrap();

    let at = timestamp(leap).unwrap();

    assert_eq!(at.as_second(), 1_483_228_799);
    assert_eq!(at.subsec_nanosecond(), 999_999_999);
}

#[test]
fn a_pre_1970_instant_becomes_chrono_s_whole_seconds_and_positive_nanoseconds() {
    // jiff's parts share the instant's sign; chrono's seconds round down and its
    // nanoseconds are never negative.
    for (seconds, nanos, chrono_parts, expected) in [
        (-10, 0, (-10, 0), "1969-12-31T23:59:50Z"),
        (
            -1,
            -500_000_000,
            (-2, 500_000_000),
            "1969-12-31T23:59:58.5Z",
        ),
        (0, -1, (-1, 999_999_999), "1969-12-31T23:59:59.999999999Z"),
    ] {
        let at = jiff::Timestamp::new(seconds, nanos).unwrap();

        let converted = utc(at).unwrap();

        assert_eq!(
            (converted.timestamp(), converted.timestamp_subsec_nanos()),
            chrono_parts,
            "({seconds}, {nanos})"
        );
        assert_eq!(converted, utc_instant(expected), "({seconds}, {nanos})");
    }
}

#[test]
fn a_pre_1970_instant_crosses_chrono_and_jiff_unchanged() {
    for text in [
        "1969-12-31T23:59:59.999999999Z",
        "1969-07-20T20:17:40.25Z",
        "1900-01-01T00:00:00Z",
    ] {
        let at = utc_instant(text);

        let round_trip = utc(timestamp(at).unwrap()).unwrap();

        assert_eq!(round_trip, at, "{text}");
    }
}
