use super::{parse_start_ms, walk_ancestors};
use std::future::ready;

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

#[tokio::test]
async fn ancestry_accepts_self_and_the_last_allowed_hop_without_a_33rd_lookup() {
    for (ancestor, accepted, expected_calls) in [
        (50, true, 0),
        (47, true, 3),
        (18, true, 32),
        (17, false, 32),
    ] {
        let mut calls = 0;
        let found = walk_ancestors(50, ancestor, |pid| {
            calls += 1;
            ready(Some(pid - 1))
        })
        .await;
        assert_eq!((found, calls), (accepted, expected_calls));
    }
}

#[tokio::test]
async fn ancestry_stops_on_missing_parents_root_and_cycles() {
    for (caller, ancestor) in [
        (0, 0),
        (-1, -1),
        (0, 42),
        (-1, 42),
        (42, -1),
        (42, 0),
        (42, 1),
        (1, 42),
    ] {
        assert!(
            !walk_ancestors(caller, ancestor, |_| -> std::future::Ready<Option<i32>> {
                panic!("invalid process queried")
            })
            .await
        );
    }
    for parent in [None, Some(-1), Some(0), Some(1), Some(50)] {
        let mut calls = Vec::new();
        assert!(
            !walk_ancestors(50, 42, |pid| {
                calls.push(pid);
                ready(parent)
            })
            .await
        );
        assert_eq!(calls, [50]);
    }
    let mut calls = Vec::new();
    assert!(
        !walk_ancestors(50, 42, |pid| {
            calls.push(pid);
            ready(Some(if pid == 50 { 49 } else { 50 }))
        })
        .await
    );
    assert_eq!(calls, [50, 49]);
}
