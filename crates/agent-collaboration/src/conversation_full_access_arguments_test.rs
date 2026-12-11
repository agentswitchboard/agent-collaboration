//! `--full-access-approval-id` on create, `prompt --new` and `settings set`:
//! which commands accept it, and which approval ids reach the Router (D119, P1).

use super::{
    ConversationArguments, ConversationCommand, INVALID_FULL_ACCESS_APPROVAL_ID,
    parse_full_access_approval_id,
};
use clap::Parser;

const APPROVAL_ID: &str = "019f0000-0000-7000-8000-0000000fa001";
const TARGET: &str = r#"{"endpoint":{"serviceId":"018f47d2-24d5-7a68-b9ec-6f759c39458f","endpointId":"claude-local"},"sessionId":"running"}"#;
const ACTOR: &str = r#"{"kind":"human","humanId":"cli-owner"}"#;

fn create_arguments(extra: &[&str]) -> Vec<String> {
    [
        "agent-collaboration conversation",
        "create",
        "--endpoint",
        "claude-local",
        "--cwd",
        "/tmp/project",
        "--mode",
        "bypassPermissions",
        "--access",
        "workspace-write",
        "--json",
    ]
    .iter()
    .chain(extra)
    .map(|argument| (*argument).to_owned())
    .collect()
}

#[test]
fn create_carries_the_approval_id_it_was_given() {
    let parsed = ConversationArguments::try_parse_from(create_arguments(&[
        "--full-access-approval-id",
        APPROVAL_ID,
    ]))
    .expect("create with an approval id");
    let ConversationCommand::Create(arguments) = parsed.command else {
        panic!("create parse selected another command");
    };
    assert_eq!(
        arguments.full_access_approval_id.as_deref(),
        Some(APPROVAL_ID)
    );
}

#[test]
fn create_refuses_an_approval_id_for_another_mac() {
    // A cross-Mac create cannot carry a full-access approval (MCP refuses the same pair).
    let refused = ConversationArguments::try_parse_from(create_arguments(&[
        "--full-access-approval-id",
        APPROVAL_ID,
        "--target-machine-id",
        "019f0000-0000-7000-8000-0000000fa002",
    ]));
    assert_eq!(
        refused.err().map(|error| error.kind()),
        Some(clap::error::ErrorKind::ArgumentConflict)
    );
}

#[test]
fn prompt_accepts_the_approval_id_only_with_new() {
    let prompt = |extra: &[&str]| {
        ConversationArguments::try_parse_from(
            [
                "agent-collaboration conversation",
                "prompt",
                "--endpoint",
                "claude-local",
                "--cwd",
                "/tmp/project",
                "--text",
                "hello",
                "--full-access-approval-id",
                APPROVAL_ID,
            ]
            .iter()
            .chain(extra),
        )
    };
    let with_new = prompt(&["--new"]).expect("prompt --new with an approval id");
    let ConversationCommand::Prompt(arguments) = with_new.command else {
        panic!("prompt parse selected another command");
    };
    assert_eq!(
        arguments.full_access_approval_id.as_deref(),
        Some(APPROVAL_ID)
    );
    // Without --new the id would be dropped silently, so it is refused before
    // anything is sent (clap's `requires` can't see an unset bool flag).
    let existing = prompt(&["--session", "running"]).expect("clap parses --session");
    let ConversationCommand::Prompt(arguments) = existing.command else {
        panic!("prompt parse selected another command");
    };
    let refused = super::prepare(&arguments).expect_err("an approval id without --new");
    assert!(
        refused.contains("--full-access-approval-id is valid only with --new"),
        "{refused}"
    );
}

#[test]
fn settings_set_accepts_the_approval_id_and_accept_does_not() {
    let settings = |action: &str, extra: &[&str]| {
        ConversationArguments::try_parse_from(
            [
                "agent-collaboration conversation",
                "settings",
                action,
                "--target",
                TARGET,
                "--actor",
                ACTOR,
                "--full-access-approval-id",
                APPROVAL_ID,
            ]
            .iter()
            .chain(extra),
        )
    };
    assert!(
        settings(
            "set",
            &["--setting", "mode", "--value", "bypassPermissions"]
        )
        .is_ok(),
        "settings set must take --full-access-approval-id"
    );
    assert_eq!(
        settings("accept", &[]).err().map(|error| error.kind()),
        Some(clap::error::ErrorKind::UnknownArgument)
    );
}

#[test]
fn only_a_canonical_uuidv7_becomes_an_approval_id() {
    assert_eq!(parse_full_access_approval_id(None), Ok(None));
    assert_eq!(
        parse_full_access_approval_id(Some(APPROVAL_ID))
            .map(|id| id.map(|id| id.as_str().to_owned())),
        Ok(Some(APPROVAL_ID.to_owned()))
    );
    for refused in [
        "not-a-uuid",
        "",
        // UUIDv4: Router identifiers are UUIDv7 only.
        "019f0000-0000-4000-8000-0000000fa001",
        // Uppercase and unhyphenated spellings are not canonical.
        "019F0000-0000-7000-8000-0000000FA001",
        "019f0000000070008000000000 0fa001",
        "019f00000000700080000000000fa001",
    ] {
        assert_eq!(
            parse_full_access_approval_id(Some(refused)),
            Err(INVALID_FULL_ACCESS_APPROVAL_ID),
            "{refused:?} must be refused"
        );
    }
}
