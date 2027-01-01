use super::{RouterDescent, RunningProgram, router_descent};
use std::path::Path;

const CLAUDE: &str = "/Users/person/.local/share/claude/versions/2.1.358";

/// The chain written from the program that asks, `agy < zsh`; `claude` stands for the
/// installed file with its version as its name.
fn judged(chain: &str, reaches_the_top: bool) -> RouterDescent {
    let programs: Vec<_> = chain
        .split(" < ")
        .zip(1..)
        .map(|(name, process)| match name {
            "claude" => RunningProgram {
                process,
                name: "2.1.358",
                file: Some(Path::new(CLAUDE)),
                is_of_this_user: true,
            },
            name => RunningProgram {
                process,
                name,
                file: None,
                is_of_this_user: true,
            },
        })
        .collect();
    router_descent(&programs, reaches_the_top)
}

#[test]
fn the_ways_in_which_a_router_starts_a_session_are_below_a_router() {
    for chain in [
        "agy < codex-router < zsh < zmx",
        // A worker of `agy acp --process-per-session` below its front process.
        "agy < agy < codex-router < zsh < zmx",
        "claude < node < codex-router < zsh < zmx",
        // An isolated Router that an agent of another Router runs.
        "agy < codex-router < zsh < claude < node < codex-router",
    ] {
        for reaches_the_top in [true, false] {
            assert_eq!(
                judged(chain, reaches_the_top),
                RouterDescent::BelowARouter,
                "{chain}"
            );
        }
    }
}

#[test]
fn a_chat_that_a_person_opens_is_not_below_a_router() {
    for chain in [
        "agy < zsh < login < rex",
        "claude < zsh < zmx",
        "codex < agent-sessions < zsh < zmx",
        // Its parent has ended.
        "agy",
    ] {
        assert_eq!(
            judged(chain, true),
            RouterDescent::NotBelowARouter,
            "{chain}"
        );
    }
}

#[test]
fn any_other_program_below_a_router_is_unknown() {
    for chain in [
        // A person's own chat in the Codex server that all chats share.
        "codex < codex-router < zsh < zmx",
        // An agent's shell, in a chat of each program.
        "agy < zsh < codex < codex-router",
        "agy < zsh < agy < codex-router",
        "claude < zsh < claude < node < codex-router",
        // The same, where the shell has replaced itself with the program.
        "agy < agy < agy < codex-router",
        "agy < zsh < agy < agy < codex-router",
        "claude < agy < agy < codex-router",
        "curl < agy < agy < codex-router",
        "agy < claude < node < codex-router",
        "claude < claude < node < codex-router",
        "claude < agy < codex-router",
        // Not the way that program is started.
        "agy < node < codex-router",
        "claude < codex-router",
        "claude < bun < codex-router",
        "agy < codex < codex-router",
        "curl < codex-router",
        "codex-router < agy < codex-router",
    ] {
        let RouterDescent::Unknown { why } = judged(chain, true) else {
            panic!("{chain} was judged");
        };
        assert!(why.contains("codex-router("), "{why}");
    }
}

#[test]
fn the_reason_tells_the_runs_of_a_program_apart() {
    let RouterDescent::Unknown { why } = judged("codex < codex-router", true) else {
        panic!("judged");
    };
    assert_eq!(
        why,
        "not a way a Router starts a session: codex(1) < codex-router(2)"
    );
}

#[test]
fn a_chain_with_a_gap_is_unknown() {
    let judged = judged("agy < zsh", false);
    assert!(
        matches!(judged, RouterDescent::Unknown { .. }),
        "{judged:?}"
    );
}

#[test]
fn a_file_of_another_program_with_a_version_as_its_name_is_not_claude() {
    let programs = [
        RunningProgram {
            process: 3,
            name: "2.1.358",
            file: Some(Path::new("/opt/other/versions/2.1.358")),
            is_of_this_user: true,
        },
        RunningProgram {
            process: 2,
            name: "node",
            file: None,
            is_of_this_user: true,
        },
        RunningProgram {
            process: 1,
            name: "codex-router",
            file: None,
            is_of_this_user: true,
        },
    ];
    let judged = router_descent(&programs, true);
    assert!(
        matches!(judged, RouterDescent::Unknown { .. }),
        "{judged:?}"
    );
}

#[test]
fn claude_is_known_by_its_own_name_too() {
    let [claude, node, router] =
        [("claude", 3), ("node", 2), ("codex-router", 1)].map(|(name, process)| RunningProgram {
            process,
            name,
            file: None,
            is_of_this_user: true,
        });

    let judged = router_descent(&[claude, node, router], true);

    assert_eq!(judged, RouterDescent::BelowARouter);
}

#[test]
fn a_router_of_another_user_started_nothing_here() {
    let [agy, router] =
        [("agy", true), ("codex-router", false)].map(|(name, is_of_this_user)| RunningProgram {
            process: 1,
            name,
            file: None,
            is_of_this_user,
        });

    let judged = router_descent(&[agy, router], true);

    assert_eq!(judged, RouterDescent::NotBelowARouter);
}

#[test]
fn a_worker_below_the_front_process_of_another_users_router_started_nothing_here() {
    let [worker, front, router] =
        [("agy", true), ("agy", true), ("codex-router", false)].map(|(name, is_of_this_user)| {
            RunningProgram {
                process: 1,
                name,
                file: None,
                is_of_this_user,
            }
        });

    let judged = router_descent(&[worker, front, router], true);

    assert_eq!(judged, RouterDescent::NotBelowARouter);
}
