use super::{PsProcessIncarnationAdapter, ancestry, answer_of, parse_start_ms, process_start};
use crate::ports::{ProcessIncarnationPort as _, ProcessStart};
use std::os::unix::process::ExitStatusExt as _;

#[test]
fn adapter_reports_current_process_as_router_pid() {
    let clock = std::sync::Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let adapter = PsProcessIncarnationAdapter(clock);
    assert_eq!(adapter.router_pid(), i32::try_from(std::process::id()).ok());
}

#[test]
fn only_an_empty_answer_without_a_complaint_means_that_the_process_is_gone() {
    let ask = |code: i32, stdout: &str, stderr: &str| {
        let answer = answer_of(std::process::Output {
            status: std::process::ExitStatus::from_raw(code << 8),
            stdout: stdout.into(),
            stderr: stderr.into(),
        });
        answer.map_or(ProcessStart::NoAnswer, |field| process_start(&field))
    };
    let start = "Wed Dec  2 04:05:06 2026\n";
    assert_eq!(ask(0, start, ""), ProcessStart::AtMs(1_796_184_306_000));
    // What `ps -p` does for a number that no process has.
    assert_eq!(ask(1, "", ""), ProcessStart::Gone);
    for (code, stdout, stderr) in [
        (1, "", "ps: Operation not permitted"),
        (0, "", "ps: out of memory"),
        (0, "not a time", ""),
    ] {
        assert_eq!(
            ask(code, stdout, stderr),
            ProcessStart::NoAnswer,
            "{stderr}"
        );
    }
}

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
