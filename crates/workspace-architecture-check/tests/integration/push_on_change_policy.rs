//! Check the recovery boundaries as source, including select! arms inside macros.
//! The RPC doctests independently require the compiler to reject ordinary submission.
use std::{fs, path::Path};

fn source(relative: &str) -> std::io::Result<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join(relative);
    fs::read_to_string(path)
}

#[test]
fn central_consumers_have_only_the_named_local_waits() {
    // A timer exception names its owner and its deadline, never a whole module.
    let consumers: &[(&str, &[(&str, &str)])] = &[
        (
            "switchboard-session-registration/src/provider_registration_recovery.rs",
            &[
                ("retry_snapshot", "sleep_for(Duration::from_secs(30))"),
                ("wait_recovery_retry", "sleep_until(at)"),
            ],
        ),
        (
            "switchboard-session-registration/src/session_control_sync.rs",
            &[],
        ),
        (
            "switchboard-session-registration/src/session_close_recovery.rs",
            &[],
        ),
        (
            "switchboard-session-registration/src/remote_session_ops.rs",
            &[],
        ),
        (
            "switchboard-session-registration/src/pending_admission_claimer.rs",
            &[("local_deadline", "sleep_until(at)")],
        ),
        (
            "switchboard-session-registration/src/session_title_calls.rs",
            &[],
        ),
        (
            "switchboard-session-registration/src/session_title_producer.rs",
            &[
                ("registered_session", "sleep_until(retry)"),
                ("await_owner_retry", "sleep_until(retry)"),
                ("wait_title_retry", "sleep_until(at)"),
                ("publish_router_title", "sleep_until(budget)"),
            ],
        ),
        (
            "switchboard-session-command-service/src/command_observation.rs",
            &[(
                "run_stage_sweeper",
                "sleep_for(self.core.limits.stage_sweep_interval)",
            )],
        ),
        (
            "switchboard-message-system/src/schedule_run_driver.rs",
            &[
                ("retry_local_scan", "sleep_for(Duration::from_secs(5))"),
                ("wait_for_prune", "sleep_until(at)"),
                ("bring_everything_to_safety", "sleep_until(next_save)"),
            ],
        ),
        (
            "switchboard-message-system/src/schedule_run_reporter.rs",
            &[
                ("observe_attempt", "sleep_until(at)"),
                (
                    "tell_until_known",
                    "sleep_until(clock.monotonic_now().after(pause))",
                ),
            ],
        ),
        (
            "switchboard-message-system/src/wake_tool_port.rs",
            &[("wait_first_fire", "sleep_until(overall_deadline)")],
        ),
        ("switchboard-message-system/src/central_work_port.rs", &[]),
        (
            "switchboard-message-system/src/machine_change_notice_driver.rs",
            &[],
        ),
        ("switchboard-message-system/src/keep_warm_tool_port.rs", &[]),
        ("collaboration-runtime/src/provider_cache_warm.rs", &[]),
        (
            "collaboration-runtime/src/provider_cache_warm/warm_tasks.rs",
            &[
                ("wait_policy_retry", "sleep_until(at)"),
                ("run_managed_timer", "sleep_until(deadline)"),
                ("run_standalone_timer", "sleep_until(deadline)"),
            ],
        ),
        (
            "collaboration-runtime/src/provider_cache_warm/terminal_claude_warm.rs",
            &[("run", "sleep_for(Duration::from_secs(1))")],
        ),
    ];
    for &(path, local_waits) in consumers {
        let code = source(path)
            .unwrap()
            .lines()
            .map(|line| line.split("//").next().unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n");
        for function in code.split("fn ") {
            let name = function.split(['(', '<', ' ']).next().unwrap_or_default();
            let mut body = function.split_whitespace().collect::<String>();
            for &(owner, allowed) in local_waits {
                if name == owner {
                    body = body.replacen(allowed, "", 1);
                }
            }
            for forbidden in [
                "sleep_for(",
                "sleep_until(",
                "sleep(",
                "interval(",
                "interval_at(",
            ] {
                assert!(
                    !body.contains(forbidden),
                    "{path} {name} introduced {forbidden}"
                );
            }
            if name == "run_managed_timer" {
                assert!(
                    !body.contains("fetch_central_policy")
                        && !body.contains("spawn_policy_resolve")
                );
            }
        }
    }
}

#[test]
fn recovery_reads_are_exclusive_to_the_catch_up_registration() {
    let source = source("central-link-protocol/src/mac_work_call.rs").unwrap();
    let entries = source
        .split_once("mac_work_calls! {")
        .unwrap()
        .1
        .split_once('}')
        .unwrap()
        .0;
    let (ordinary, recovery) = entries.split_once(';').unwrap();
    let reads = [
        "EndedSessionsSinceRpc",
        "ListClosedMachineSessionsRpc",
        "ReadMachineSessionControlStateRpc",
    ];
    for marker in reads {
        assert!(recovery.contains(marker), "{marker} missing from catch-up");
        assert!(!ordinary.contains(marker), "{marker} is ordinary work");
        assert!(!source.contains(&format!("impl MacWorkRpc for {marker}")));
    }
    assert_eq!(recovery.matches("Rpc)").count(), reads.len());
}

#[test]
fn each_event_grants_only_two_delayed_retries() {
    for (owner, schedule, consumers) in [
        (
            "collaboration-runtime/src/provider_cache_warm.rs",
            "POLICY_RETRIES",
            &[
                "collaboration-runtime/src/provider_cache_warm/warm_tasks.rs",
                "collaboration-runtime/src/provider_cache_warm/terminal_claude_warm.rs",
            ][..],
        ),
        (
            "switchboard-session-registration/src/lib.rs",
            "EVENT_RETRIES",
            &[
                "switchboard-session-registration/src/pending_admission_claimer.rs",
                "switchboard-session-registration/src/provider_registration_recovery.rs",
                "switchboard-session-registration/src/session_title_producer.rs",
            ][..],
        ),
    ] {
        let compact = |path: &str| {
            source(path)
                .unwrap()
                .lines()
                .map(|line| line.split("//").next().unwrap_or_default())
                .collect::<String>()
                .split_whitespace()
                .collect::<String>()
        };
        assert!(
            compact(owner).contains(&format!(
                "const{schedule}:[Duration;2]=[Duration::from_secs(5),Duration::from_secs(30)];"
            )),
            "{owner} must stop after the third try"
        );
        for consumer in consumers {
            let body = compact(consumer);
            assert!(
                body.contains(&format!("{schedule}.get(")),
                "{consumer} must use the finite retry schedule"
            );
            assert!(
                !body.contains(".cycle("),
                "{consumer} must park after exhaustion"
            );
        }
    }
}
