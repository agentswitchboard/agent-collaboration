use super::{PsProcessIncarnationAdapter, ancestry, answer_of, parse_start_ms, process_start};
use crate::ports::{ProcessIncarnationPort as _, ProcessStart};
use std::os::unix::process::ExitStatusExt as _;

#[test]
fn ancestor_rows_preserve_executable_paths_and_updated_harness_names() {
    use crate::domain::RexInteractiveHarness;
    let rows = super::parse_ancestor_rows(
        " 41 501 Wed Dec  2 04:05:06 2026   /Applications/Rex Server.app/Rex Server  \n\
         42 501 Wed Dec  2 04:05:06 2026 /tools/claude/versions/2.1.358\n\
         43 501 Wed Dec  2 04:05:06 2026 /tools/agy.123.old\n\
         44 501 Wed Dec  2 04:05:06 2026 -zsh\n",
    )
    .unwrap();
    let processes: Vec<_> = rows
        .iter()
        .map(|row| super::identify(row, &row.command).unwrap())
        .collect();
    let [server, claude, agy, shell] = processes.as_slice() else {
        panic!("missing processes")
    };
    assert_eq!(server.program.pid, 41);
    assert_eq!(server.program.user_id, 501);
    assert_eq!(server.started_at_ms, 1_796_184_306_000);
    assert_eq!(
        server.program.path.as_deref(),
        Some("/Applications/Rex Server.app/Rex Server")
    );
    assert_eq!(server.program.name, "Rex Server");
    assert!(RexInteractiveHarness::Claude.accepts(&claude.program));
    assert!(RexInteractiveHarness::Antigravity.accepts(&agy.program));
    assert_eq!(shell.program.name, "zsh");
}

#[test]
fn only_a_clean_empty_listing_proves_all_ancestors_exited() {
    let listing = |stderr: &str| {
        answer_of(std::process::Output {
            status: std::process::ExitStatus::from_raw(1 << 8),
            stdout: vec![],
            stderr: stderr.into(),
        })
        .and_then(|text| super::parse_ancestor_rows(&text))
    };
    assert!(listing("").unwrap().is_empty());
    assert!(listing("ps: permission denied").is_none());
    for invalid in [
        "x 501 Wed Dec 2 04:05:06 2026 agy",
        "41 -1 Wed Dec 2 04:05:06 2026 agy",
        "41 501 Wed Dec 2 04:05:06 2026  ",
        "41 501 Wed Dec 2 25:05:06 2026 agy",
        "41 501 Wed Dec 2 04:05:06 2026 agy\nmalformed",
    ] {
        assert!(super::parse_ancestor_rows(invalid).is_none(), "{invalid}");
    }
}

#[test]
fn interpreter_scripts_are_matched_by_pid_after_flags() {
    let rows = super::parse_ancestor_rows(
        "41 501 Wed Dec 2 04:05:06 2026 /Program Files/node\n42 501 Wed Dec 2 04:05:06 2026 bun",
    )
    .unwrap();
    let mut programs: Vec<_> = rows
        .into_iter()
        .map(|row| {
            let process = super::identify(&row, &row.command).unwrap();
            (row.command, process)
        })
        .collect();
    super::attach_scripts(&mut programs,
        "42 bun --smol /app/claude.js arg\n41 /Program Files/node --max-old-space-size=512 /app/codex.js arg",
    ).unwrap();
    let scripts: Vec<_> = programs
        .iter()
        .map(|(_, p)| p.program.script.as_deref())
        .collect();
    assert_eq!(scripts, [Some("/app/codex.js"), Some("/app/claude.js")]);
    assert!(super::attach_scripts(&mut programs, "invalid").is_none());
}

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
