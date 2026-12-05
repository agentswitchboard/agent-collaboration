//! Argument rejection is machine-readable before service discovery or native dispatch.

/// Groups with active Central-backed tools and retired legacy subcommands.
const LINK_GROUPS: [&str; 12] = [
    "thread",
    "project",
    "post",
    "work-trail",
    "workspace",
    "area",
    "inbox",
    "request",
    "role",
    "dependency",
    "backlog",
    "reference",
];

/// `approval list` left this list under `approvals/R48`: `approval` is the parent-session
/// approval group again; `question` stays retired.
const RETIRED_GROUP_COMMANDS: [[&str; 2]; 33] = [
    ["instruction", "show"],
    ["run", "show"],
    ["automation", "status"],
    ["delivery", "list"],
    ["revision", "list"],
    ["operation", "show"],
    ["board", "workspace"],
    ["request-effects", "show"],
    ["workspace", "create"],
    ["project", "list"],
    ["repository", "list"],
    ["post", "post"],
    ["thread", "watch"],
    ["inbox", "workspaces"],
    ["search", "resources"],
    ["workstream", "list"],
    ["task", "list"],
    ["subtask", "list"],
    ["work-trail", "redact"],
    ["adr", "list"],
    ["fact", "list"],
    ["feed", "read"],
    ["role", "list"],
    ["view", "work"],
    ["process", "show"],
    ["move", "show"],
    ["hook", "list"],
    ["message", "history"],
    ["show", "push-id"],
    ["question", "list"],
    ["journal", "status"],
    ["journal", "read"],
    ["addresses", "list"],
];

#[test]
fn retired_command_groups_answer_not_available_in_json_and_never_reach_the_picker() {
    let service = tempfile::tempdir().expect("empty service directory");
    for [group, leaf] in RETIRED_GROUP_COMMANDS {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
            .args([group, leaf, "--json"])
            .arg("--service-directory")
            .arg(service.path())
            .output()
            .expect("CLI executes");
        assert_eq!(output.status.code(), Some(2), "{group} {leaf}");
        let value: serde_json::Value =
            serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
                panic!(
                    "{group} {leaf} must return JSON: {error}; stderr={}",
                    String::from_utf8_lossy(&output.stderr)
                )
            });
        assert_eq!(value["kind"], "error", "{group} {leaf}: {value}");
        assert_eq!(value["error"]["kind"], "invalidUsage", "{group} {leaf}");
        assert_eq!(value["error"]["stage"], "validation", "{group} {leaf}");
        assert_eq!(
            value["error"]["message"], "not available in this build",
            "{group} {leaf}"
        );
        assert_eq!(
            value["error"]["nextAction"], "correctRequest",
            "{group} {leaf}"
        );
    }
}

#[test]
fn retired_command_groups_and_their_help_refuse_in_plain_output() {
    let service = tempfile::tempdir().expect("empty service directory");
    for [group, leaf] in RETIRED_GROUP_COMMANDS {
        // Link groups and `message` print their carried commands' help; retired leaves still refuse.
        let group_help =
            (!LINK_GROUPS.contains(&group) && group != "message").then_some([group, "--help"]);
        for arguments in std::iter::once([group, leaf]).chain(group_help) {
            let output = std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
                .args(arguments)
                .arg("--service-directory")
                .arg(service.path())
                .output()
                .expect("CLI executes");
            assert_eq!(output.status.code(), Some(2), "{arguments:?}");
            assert!(output.stdout.is_empty(), "{arguments:?} printed usage");
            assert_eq!(
                String::from_utf8_lossy(&output.stderr),
                format!("agent-collaboration {group}: not available in this build\n"),
                "{arguments:?}"
            );
        }
    }
}

#[test]
fn a_retired_command_passed_as_one_argument_refuses_and_never_reaches_the_picker() {
    let service = tempfile::tempdir().expect("empty service directory");
    for [group, leaf] in RETIRED_GROUP_COMMANDS {
        let quoted = format!("{group} {leaf}");
        let plain = std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
            .arg(&quoted)
            .arg("--service-directory")
            .arg(service.path())
            .output()
            .expect("CLI executes");
        assert_eq!(plain.status.code(), Some(2), "{quoted:?}");
        assert!(plain.stdout.is_empty(), "{quoted:?} printed to stdout");
        assert_eq!(
            String::from_utf8_lossy(&plain.stderr),
            format!("agent-collaboration {group}: not available in this build\n"),
            "{quoted:?}"
        );
        // JSON whether the switch is inside the quoted argument or after it.
        let inside = vec![format!("{quoted} --json")];
        let after = vec![quoted.clone(), "--json".to_owned()];
        for arguments in [inside, after] {
            let output = std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
                .args(&arguments)
                .arg("--service-directory")
                .arg(service.path())
                .output()
                .expect("CLI executes");
            assert_eq!(output.status.code(), Some(2), "{arguments:?}");
            let value: serde_json::Value =
                serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
                    panic!(
                        "{arguments:?} must return JSON: {error}; stderr={}",
                        String::from_utf8_lossy(&output.stderr)
                    )
                });
            assert_eq!(value["error"]["kind"], "invalidUsage", "{arguments:?}");
            assert_eq!(
                value["error"]["message"], "not available in this build",
                "{arguments:?}"
            );
        }
    }
}

#[test]
fn conversation_operation_still_reaches_its_own_command() {
    // `operation` is a retired group only as the first word; here it is a conversation leaf.
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args(["conversation", "operation", "show", "--json"])
        .output()
        .expect("CLI executes");
    assert_eq!(output.status.code(), Some(2));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "conversation operation must answer JSON: {error}; stderr={}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    assert_eq!(value["error"]["stage"], "validation", "{value}");
    assert_ne!(
        value["error"]["message"], "not available in this build",
        "conversation operation was refused as a retired group: {value}"
    );
}

#[test]
#[cfg(debug_assertions)]
fn explicit_native_passthrough_keeps_a_retired_word_for_codex() {
    // A launch whose first argument is a `--` option forwards trailing words to Codex,
    // including one that names a retired group.
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args([
            "--provider",
            "codex",
            "--local",
            "--new",
            "--dry-run",
            "--",
            "wake send",
        ])
        .env_remove("CODEX_ROUTER_USE_HOME_DEFAULT")
        .env_remove("CODEX_ROUTER_DEBUG_APP_SERVER_SOCKET")
        .env("PATH", "")
        .output()
        .expect("CLI executes");
    assert!(
        output.status.success(),
        "passthrough was refused: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let launch = String::from_utf8_lossy(&output.stdout);
    assert!(launch.starts_with("codex"), "{launch}");
    assert!(launch.contains("wake send"), "{launch}");
}

#[test]
fn top_level_help_no_longer_lists_retired_command_groups() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .arg("--help")
        .output()
        .expect("CLI executes");
    assert!(output.status.success());
    let help = String::from_utf8_lossy(&output.stdout);
    for [group, leaf] in RETIRED_GROUP_COMMANDS {
        let retired = if group == "message" || LINK_GROUPS.contains(&group) {
            format!("  {group} {leaf}")
        } else {
            format!("  {group} ")
        };
        assert!(
            !help.lines().any(|line| line.starts_with(&retired)),
            "help still lists {retired}: {help}"
        );
    }
    assert!(help.contains("  conversation operation show|wait|reconcile"));
    assert!(help.contains("  message send "));
    assert!(help.contains("  message status "));
    assert!(help.contains("  thread show "));
    assert!(help.contains("  project show "));
    assert!(help.contains("  post show "));
    assert!(help.contains("  thread list "));
    assert!(help.contains("  post list "));
    assert!(help.contains("  post search "));
    assert!(help.contains("  work-trail show "));
    assert!(help.contains("  thread resolve "));
    assert!(help.contains("  thread leave "));
    assert!(help.contains("  workspace list "));
    assert!(help.contains("  approval list "));
    assert!(help.contains("  approval pass-on "));
}

#[test]
fn approval_is_served_again_and_is_never_refused_as_retired() {
    // `approvals/R48`: the group parses its own grammar and reaches the Router; an empty
    // service directory has no Router, so the call fails at transport, not as retired.
    let service = tempfile::tempdir().expect("empty service directory");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args(["approval", "list", "--json"])
        .arg("--service-directory")
        .arg(service.path())
        .env("SWITCHBOARD_SESSION_ID", "provider/parent")
        .env_remove("SWITCHBOARD_MCP_BEARER_TOKEN")
        .output()
        .expect("CLI executes");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stdout.contains("not available in this build")
            && !stderr.contains("not available in this build"),
        "approval list was refused as retired: {stdout} {stderr}"
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("approval list JSON: {error}; {stderr}"));
    assert_eq!(value["kind"], "refused", "{value}");
    assert_eq!(output.status.code(), Some(3), "{value}");
    let usage = std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args(["approval", "decide", "019f0000-0000-7000-8000-000000000001", "--json"])
        .output()
        .expect("CLI executes");
    assert_eq!(usage.status.code(), Some(2), "an answer is required");
}

/// Each link group's carried commands, as its help must list them.
const LINK_GROUP_COMMANDS: [(&str, &[&str]); 12] = [
    (
        "thread",
        &["show", "list", "resolve", "leave", "post", "create", "join"],
    ),
    ("project", &["show", "create", "update", "set-status"]),
    ("post", &["show", "list", "search"]),
    ("work-trail", &["show", "add"]),
    ("workspace", &["list"]),
    ("area", &["list", "create", "update", "archive"]),
    ("inbox", &["fetch", "acknowledge"]),
    ("request", &["status"]),
    (
        "role",
        &[
            "project-grant",
            "project-release",
            "deliverable-grant",
            "deliverable-release",
        ],
    ),
    ("dependency", &["add", "remove"]),
    ("backlog", &["add", "update", "remove", "close"]),
    ("reference", &["add", "remove", "link-add", "link-remove"]),
];

#[test]
fn a_link_group_s_help_and_the_bare_group_list_its_carried_commands() {
    let run = |arguments: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
            .args(arguments)
            .output()
            .expect("CLI executes")
    };
    let lists = |text: &str, command: &str| {
        text.lines()
            .any(|line| line.trim_start().starts_with(&format!("{command} ")))
    };
    assert_eq!(LINK_GROUP_COMMANDS.map(|(group, _)| group), LINK_GROUPS);

    for (group, commands) in LINK_GROUP_COMMANDS
        .into_iter()
        .chain([("message", &["send", "status", "inbox"][..])])
    {
        let help = run(&[group, "--help"]);
        let bare = run(&[group]);

        assert_eq!(help.status.code(), Some(0), "{group} --help");
        let help_text = String::from_utf8_lossy(&help.stdout);
        assert!(
            help_text.contains(&format!("agent-collaboration {group}")),
            "{help_text}"
        );
        assert!(
            !help_text.contains("not available in this build"),
            "{help_text}"
        );
        // With no subcommand clap prints the same help as a usage error, on stderr.
        assert_eq!(bare.status.code(), Some(2), "bare {group}");
        let bare_text = String::from_utf8_lossy(&bare.stderr);
        assert!(
            !bare_text.contains("not available in this build"),
            "{bare_text}"
        );
        for command in commands {
            assert!(
                lists(&help_text, command),
                "{group} help lists {command}: {help_text}"
            );
            assert!(
                lists(&bare_text, command),
                "bare {group} lists {command}: {bare_text}"
            );
        }
    }
}

#[test]
fn finite_control_groups_keep_json_for_missing_required_arguments() {
    let cases: &[&[&str]] = &[
        &["endpoints", "invalid-action", "--json"],
        &["sessions", "list", "--json"],
        &["session", "inspect", "--json"],
        &["conversation", "prompt", "--json"],
    ];

    for arguments in cases {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
            .args(*arguments)
            .output()
            .unwrap_or_else(|error| panic!("command {arguments:?}: {error}"));
        assert_eq!(output.status.code(), Some(2), "command {arguments:?}");
        let record: serde_json::Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("JSON for {arguments:?}: {error}"));
        assert_eq!(record["error"]["kind"], "invalidField");
        assert_eq!(record["error"]["stage"], "validation");
        assert_eq!(record["error"]["nextAction"], "correctRequest");
    }
}

#[test]
fn resume_fork_and_new_accept_absent_model_or_effort() {
    // Arrange: resume and fork omit the choices; --new omits them too.
    let resume = [
        "conversation",
        "prompt",
        "--endpoint",
        "codex-local",
        "--cwd",
        "/tmp",
        "--session",
        "01a0a9aa-0393-7a30-aeca-c7c77d679774",
        "--text",
        "hello",
        "--json",
    ];
    let fresh = [
        "conversation",
        "prompt",
        "--endpoint",
        "codex-local",
        "--cwd",
        "/tmp",
        "--new",
        "--model",
        "gpt-5.6-sol",
        "--access",
        "workspace-write",
        "--text",
        "hello",
        "--json",
    ];

    let forked = [
        "conversation",
        "prompt",
        "--endpoint",
        "codex-local",
        "--cwd",
        "/tmp",
        "--fork",
        "01a0a9aa-0393-7a30-aeca-c7c77d679774",
        "--access",
        "workspace-write",
        "--text",
        "hello",
        "--json",
    ];

    // A test-owned, empty service directory: the requests never reach a
    // running Router, so nothing is prompted or forked anywhere.
    let service = tempfile::tempdir().expect("service directory");
    let run = |arguments: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
            .args(arguments)
            .arg("--service-directory")
            .arg(service.path())
            .output()
            .expect("CLI executes")
    };

    // Act.
    let resumed = run(&resume);
    let forked_output = run(&forked);
    let created = run(&fresh);

    // Assert: all three requests pass optional model and effort validation.
    let record: serde_json::Value =
        serde_json::from_slice(&resumed.stdout).expect("JSON conversation record");
    assert_ne!(
        record["error"]["stage"], "validation",
        "resume must not require --effort: {record}"
    );
    let fork_record: serde_json::Value =
        serde_json::from_slice(&forked_output.stdout).expect("JSON conversation record");
    assert_ne!(
        fork_record["error"]["stage"], "validation",
        "fork inherits the source thread's model and effort: {fork_record}"
    );
    assert_eq!(created.status.code(), Some(3));
    let records = serde_json::Deserializer::from_slice(&created.stdout)
        .into_iter::<serde_json::Value>()
        .collect::<Result<Vec<_>, _>>()
        .expect("create start and failure records");
    assert_eq!(records[0]["kind"], "conversationOperationStarted");
    assert!(records[0]["operationId"].as_str().is_some());
    let failure = records.last().expect("failure record");
    assert_ne!(failure["error"]["stage"], "validation", "{failure}");
}

#[test]
fn conversation_invalid_choices_are_rejected_before_service_discovery() {
    let cases = [
        (
            vec![
                "conversation",
                "prompt",
                "--endpoint",
                "codex-local",
                "--cwd",
                "/tmp",
                "--session",
                "01a0a9aa-0393-7a30-aeca-c7c77d679774",
                "--model",
                "gpt-5.6-sol",
                "--effort",
                "medium",
                "--text",
                "hello",
                "--json",
            ],
            "model is fixed for a thread; fork to change it",
        ),
        (
            vec![
                "conversation",
                "prompt",
                "--endpoint",
                "codex-local",
                "--cwd",
                "/tmp",
                "--new",
                "--model",
                "gpt-5.6-sol",
                "--effort",
                "medium",
                "--text",
                "hello",
                "--json",
            ],
            "--access",
        ),
        (
            vec![
                "conversation",
                "prompt",
                "--endpoint",
                "codex-local",
                "--cwd",
                "/tmp",
                "--new",
                "--model",
                "gpt-5.6-sol",
                "--effort",
                "medium",
                "--access",
                "full-access",
                "--text",
                "hello",
                "--json",
            ],
            "invalid value 'full-access'",
        ),
        (
            vec![
                "conversation",
                "prompt",
                "--endpoint",
                "codex-local",
                "--cwd",
                "/tmp",
                "--session",
                "01a0a9aa-0393-7a30-aeca-c7c77d679774",
                "--effort",
                "medium",
                "--access",
                "write-restricted",
                "--text",
                "hello",
                "--json",
            ],
            "access is fixed for a thread",
        ),
    ];
    for (arguments, expected) in cases {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
            .args(arguments)
            .output()
            .expect("CLI executes");
        assert_eq!(output.status.code(), Some(2));
        let record: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON error");
        assert!(
            record["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains(expected)),
            "{record}"
        );
    }
}

#[test]
fn session_discovery_and_rename_validate_required_choices_before_connecting() {
    let cases: &[(&[&str], &str)] = &[
        (
            &[
                "sessions",
                "list",
                "--endpoint",
                "codex-local",
                "--view",
                "stored",
                "--source",
                "all",
                "--json",
            ],
            "--cwd",
        ),
        (
            &[
                "sessions",
                "list",
                "--endpoint",
                "codex-local",
                "--view",
                "stored",
                "--any",
                "--cwd",
                "/tmp",
                "--source",
                "all",
                "--json",
            ],
            "exactly one",
        ),
        (
            &[
                "session",
                "rename",
                "--endpoint",
                "codex-local",
                "--session",
                "01a0a9aa-0393-7a30-aeca-c7c77d679774",
                "--name",
                "",
                "--json",
            ],
            "--name",
        ),
    ];
    for (arguments, expected) in cases {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
            .args(*arguments)
            .output()
            .expect("CLI executes");
        assert_eq!(output.status.code(), Some(2), "{arguments:?}");
        let record: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON error");
        assert!(
            record["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains(expected)),
            "{record}"
        );
    }
}
