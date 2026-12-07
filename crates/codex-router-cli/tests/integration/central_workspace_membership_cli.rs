//! The compiled `codex-router central workspace` membership subcommands
//! (`workspace-collaboration/DEL-04`): the executable carries each command,
//! refuses an unassignable role, and dispatches a membership call as far as
//! reading its Central target, without touching the keychain or the network.
use std::{io, path::Path, process::Output};

const WORKSPACE: &str = "019f0000-0000-7000-8000-00000000f101";
const PERSON: &str = "019f0000-0000-7000-8000-00000000d204";

fn compiled_cli(home: &Path, args: &[&str]) -> io::Result<Output> {
    std::process::Command::new(env!("CARGO_BIN_EXE_codex-router"))
        .env("HOME", home)
        .env("OTEL_SDK_DISABLED", "true")
        .env_remove("CODEX_ROUTER_DEBUG_ROUTER_ROOT")
        .env_remove("CODEX_ROUTER_USE_HOME_DEFAULT")
        .args(args)
        .output()
}

#[test]
fn the_compiled_cli_carries_every_membership_subcommand() {
    let home = tempfile::tempdir().expect("fixture home");
    let help = compiled_cli(home.path(), &["central", "workspace", "--help"])
        .expect("run signed Router CLI");
    assert!(help.status.success(), "{help:?}");
    let text = String::from_utf8_lossy(&help.stdout);
    for subcommand in [
        "create",
        "add-member",
        "update-member-role",
        "remove-member",
        "leave",
        "join-as-owner",
        "members",
    ] {
        assert!(
            text.contains(subcommand),
            "{subcommand} missing from:\n{text}"
        );
    }
    let help = compiled_cli(
        home.path(),
        &["central", "workspace", "add-member", "--help"],
    )
    .expect("run signed Router CLI");
    assert!(help.status.success(), "{help:?}");
    let text = String::from_utf8_lossy(&help.stdout);
    for flag in [
        "--workspace-id",
        "--person-id",
        "--role",
        "--operation-id",
        "--json",
    ] {
        assert!(text.contains(flag), "{flag} missing from:\n{text}");
    }
    // `members --json` prints one `membersPage`; `--after` continues from its `next`.
    let help = compiled_cli(home.path(), &["central", "workspace", "members", "--help"])
        .expect("run signed Router CLI");
    assert!(help.status.success(), "{help:?}");
    let text = String::from_utf8_lossy(&help.stdout);
    for flag in ["--workspace-id", "--after", "--limit", "--json"] {
        assert!(text.contains(flag), "{flag} missing from:\n{text}");
    }
}

#[test]
fn the_compiled_cli_refuses_an_unassignable_role_and_reads_the_target_before_any_call() {
    let home = tempfile::tempdir().expect("fixture home");
    let refused = compiled_cli(
        home.path(),
        &[
            "central",
            "workspace",
            "add-member",
            "--workspace-id",
            WORKSPACE,
            "--person-id",
            PERSON,
            "--role",
            "member",
        ],
    )
    .expect("run signed Router CLI");
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("use manager or operator"),
        "{refused:?}"
    );

    let missing = home.path().join("missing-target.json");
    let unreadable = compiled_cli(
        home.path(),
        &[
            "central",
            "workspace",
            "members",
            "--workspace-id",
            WORKSPACE,
            "--target",
            missing.to_str().expect("UTF-8 fixture path"),
        ],
    )
    .expect("run signed Router CLI");
    assert_eq!(unreadable.status.code(), Some(2), "{unreadable:?}");
    assert!(unreadable.stdout.is_empty(), "{unreadable:?}");
    assert!(
        !String::from_utf8_lossy(&unreadable.stderr).contains("unrecognized subcommand"),
        "{unreadable:?}"
    );
}
