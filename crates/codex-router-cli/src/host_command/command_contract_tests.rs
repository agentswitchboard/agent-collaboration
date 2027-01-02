//! Existing Host command and root validation contracts.

use super::*;

#[test]
fn parsed_host_mcp_bind_resolves_the_effective_launch_input() {
    let cases = [
        (
            "normal omitted bind",
            Vec::new(),
            false,
            SocketAddr::from(([127, 0, 0, 1], 19742)),
        ),
        (
            "isolated debug omitted bind",
            Vec::new(),
            true,
            SocketAddr::from(([127, 0, 0, 1], 18788)),
        ),
        (
            "explicit ephemeral bind",
            vec![OsString::from("--mcp-bind"), OsString::from("127.0.0.1:0")],
            false,
            SocketAddr::from(([127, 0, 0, 1], 0)),
        ),
        (
            "explicit nondefault bind",
            vec![
                OsString::from("--mcp-bind"),
                OsString::from("127.0.0.1:19000"),
            ],
            false,
            SocketAddr::from(([127, 0, 0, 1], 19000)),
        ),
    ];

    for (case, arguments, isolated_debug, expected_bind) in cases {
        let cli_arguments = std::iter::once(OsString::from("codex-router"))
            .chain(std::iter::once(OsString::from("host")))
            .chain(arguments);
        let parsed = crate::CliCommand::parse(cli_arguments).expect("Host command parses");
        let crate::CliCommand::Host(command) = parsed else {
            panic!("expected parsed Host command, got {parsed:?}");
        };
        assert_eq!(
            resolve_host_ports(
                tempfile::tempdir().expect("root").path(),
                isolated_debug,
                command.port_overrides()
            )
            .expect("resolved launch input")
            .mcp_bind(),
            expected_bind,
            "{case}"
        );
    }
}

#[test]
fn explicit_host_port_overrides_keep_the_selected_port() {
    for port in [8787, 9876] {
        let command = HostCommand::parse(vec![
            OsString::from("--port"),
            OsString::from(port.to_string()),
        ])
        .expect("explicit Host port");

        assert_eq!(command.port, Some(port));
    }
}

#[test]
fn operator_deadlines_cover_their_owned_lifecycle_bounds() {
    assert!(
        operator_request_deadline(HostAction::Restart)
            > codex_router_host::APP_SERVER_SHUTDOWN_TIMEOUT,
        "whole-Host restart must outlive the app-server shutdown bound"
    );
    assert!(
        operator_request_deadline(HostAction::AppServer {
            action: AppServerAction::Restart
        }) > codex_router_host::APP_SERVER_SHUTDOWN_TIMEOUT,
        "app-server restart must outlive its complete shutdown bound"
    );
    assert!(
        operator_request_deadline(HostAction::AppServer {
            action: AppServerAction::Update
        }) > Duration::from_secs(15 * 60),
        "update transport must outlive the updater's own deadline"
    );
    assert_eq!(
        replacement_outcome::REPLACEMENT_CONVERGENCE_DEADLINE,
        Duration::from_secs(40),
        "replacement convergence starts only after old-host EOF"
    );
}

#[test]
fn sdk_path_and_cursor_arguments_select_independent_providers() {
    let command = HostCommand::parse(vec![
        OsString::from("--claude-sdk-path"),
        OsString::from("/tmp/sdk.mjs"),
        OsString::from("--cursor-acp-executable"),
        OsString::from("/tmp/agent"),
        OsString::from("--cursor-acp-arguments"),
        OsString::from("acp"),
    ])
    .expect("provider launch arguments");

    let launches = external_provider_launches(&command).expect("validated launches");
    assert_eq!(launches.len(), 2);
    assert_eq!(launches[0].launch.executable, Path::new("node"));
    assert!(launches[0].launch.arguments.is_empty());
    assert_eq!(launches[1].launch.arguments, vec!["acp"]);
}

#[test]
fn retired_claude_flags_report_the_sdk_migration_and_are_hidden_from_help() {
    for args in [
        &["--claude-acp-executable", "/tmp/adapter"][..],
        &["--claude-acp-arguments", "--permission-mode"],
        &["--claude-acp-arguments=dlx"],
        &["--claude-acp-executable"],
        &["--claude-sdk-path", "/sdk", "--claude-acp-arguments", "acp"],
        &[
            "app-server",
            "restart",
            "--claude-acp-executable",
            "/tmp/adapter",
        ],
    ] {
        let error = HostCommand::parse(args.iter().map(OsString::from).collect()).unwrap_err();
        assert_eq!(
            error,
            "--claude-acp-executable and --claude-acp-arguments have been retired; Claude now runs through the native Claude Agent SDK. Use --claude-sdk-path or providers.claude.sdkPath in settings.jsonc."
        );
    }
    let help = HostCommand::parse(vec!["--help".into()]).unwrap_err();
    assert!(help.contains("--claude-sdk-path"));
    assert!(!help.contains("--claude-acp-"));
}

#[test]
fn provider_operation_retention_defaults_to_storage_policy_and_keeps_day_override() {
    let default = HostCommand::parse(Vec::new()).expect("default host command");
    assert_eq!(default.provider_operation_retention_days(), None);
    let custom = HostCommand::parse(vec![
        OsString::from("--provider-operation-retention-days"),
        OsString::from("7"),
    ])
    .expect("custom retention");
    assert_eq!(
        custom
            .provider_operation_retention_days()
            .map(|days| days.get()),
        Some(7)
    );
    assert!(
        HostCommand::parse(vec![
            OsString::from("--provider-operation-retention-days"),
            OsString::from("0"),
        ])
        .is_err()
    );
}

#[test]
fn owner_human_id_override_is_validated_at_cli_boundary() {
    let command = HostCommand::parse(vec![
        OsString::from("--owner-human-id"),
        OsString::from("chosen-owner"),
    ])
    .expect("valid owner id");
    assert_eq!(
        command
            .owner_human_id
            .as_ref()
            .map(message_board::HumanId::as_str),
        Some("chosen-owner")
    );
    assert!(
        HostCommand::parse(vec![OsString::from("--owner-human-id"), OsString::from("")]).is_err()
    );
}

#[test]
fn router_root_parent_segment_is_a_typed_error() {
    assert!(matches!(
        validate_router_root(Path::new("/tmp/private/../router")),
        Err(HostCommandError::RouterRootParentSegment)
    ));
}

#[tokio::test]
async fn claude_upstream_override_requires_debug_isolation_before_launch() {
    let context = CliContext::new(vec![(
        "CODEX_ROUTER_DEBUG_CLAUDE_UPSTREAM_BASE_URL".to_owned(),
        "http://127.0.0.1:18888".to_owned(),
    )]);
    let command = HostCommand::parse(Vec::new()).expect("default Host command");
    let error = run_host_command(&mut Vec::new(), command, &context, None)
        .await
        .expect_err("a Claude endpoint override requires isolated debug Host mode");

    assert!(matches!(
        error,
        HostCommandError::RouterRoot(message)
            if message == "debug Claude upstream override requires --require-debug-isolation in a debug build"
    ));
}

/// Oracle: D1 R19 — `--antigravity-acp-arguments` that switch every
/// permission check off refuse the start, naming the rule; ordinary
/// Antigravity arguments start it under its own endpoint.
#[test]
fn antigravity_launch_flags_start_it_but_refuse_full_access() {
    let ordinary = HostCommand::parse(vec![
        OsString::from("--antigravity-acp-executable"),
        OsString::from("/tmp/agy"),
        OsString::from("--antigravity-acp-arguments"),
        OsString::from("acp"),
    ])
    .expect("antigravity launch arguments");
    let full_access = HostCommand::parse(vec![
        OsString::from("--antigravity-acp-executable"),
        OsString::from("/tmp/agy"),
        OsString::from("--antigravity-acp-arguments"),
        OsString::from("acp"),
        OsString::from("--antigravity-acp-arguments"),
        OsString::from("--dangerously-skip-permissions"),
    ])
    .expect("parsed");

    let launches = external_provider_launches(&ordinary).expect("ordinary launch");
    let refused = external_provider_launches(&full_access).expect_err("full access refused");

    assert_eq!(launches.len(), 1);
    assert_eq!(
        String::from(launches[0].endpoint_id.clone()),
        "antigravity-local"
    );
    assert_eq!(launches[0].launch.arguments, vec!["acp"]);
    assert!(refused.to_string().contains("D1 R19"), "{refused}");
}

/// Oracle: agy parses flags with Go's `flag`, which takes one dash as two:
/// the single-dash forms switch every check off too and are refused (D1 R19).
#[test]
fn antigravity_single_dash_full_access_flags_are_refused() {
    for flag in [
        "-dangerously-skip-permissions",
        "-dangerously-skip-permissions=true",
        "-dangerously-skip-permissions=1",
    ] {
        let command = HostCommand::parse(vec![
            OsString::from("--antigravity-acp-executable"),
            OsString::from("/tmp/agy"),
            OsString::from("--antigravity-acp-arguments"),
            OsString::from("acp"),
            OsString::from("--antigravity-acp-arguments"),
            OsString::from(flag),
        ])
        .expect("parsed");

        let refused = external_provider_launches(&command).expect_err(flag);

        assert!(refused.to_string().contains("D1 R19"), "{flag}: {refused}");
    }
}

#[test]
fn host_subcommands_reject_start_only_flags_instead_of_silently_discarding_them() {
    for (args, expected_flag) in [
        (&["restart", "--port", "9999"][..], "--port"),
        (&["--port", "9999", "restart"][..], "--port"),
        (
            &["restart", "--antigravity-acp-executable", "/tmp/agy"][..],
            "--antigravity-acp-executable",
        ),
        (
            &["--antigravity-acp-executable", "/tmp/agy", "restart"][..],
            "--antigravity-acp-executable",
        ),
        (&["stop", "--mcp-bind", "127.0.0.1:19000"][..], "--mcp-bind"),
        (
            &["status", "--owner-human-id", "alice"][..],
            "--owner-human-id",
        ),
        (&["router", "restart", "--port=9999"][..], "--port"),
        (
            &["app-server", "restart", "--claude-sdk-path", "/tmp/sdk.mjs"][..],
            "--claude-sdk-path",
        ),
        (
            &[
                "app-server",
                "update",
                "--provider-operation-retention-days",
                "7",
            ][..],
            "--provider-operation-retention-days",
        ),
    ] {
        let error = HostCommand::parse(args.iter().map(OsString::from).collect())
            .expect_err(&format!("expected subcommand to reject {args:?}"));
        assert!(
            error.contains(expected_flag),
            "expected error for {args:?} to name {expected_flag}, got: {error}"
        );
        assert!(
            error.contains("codex-router host") && error.contains("settings.jsonc"),
            "expected actionable guidance for {args:?}, got: {error}"
        );
    }

    // Global flags continue to work before and after subcommands.
    for args in [
        &["restart", "--router-root", "/tmp/host-root"][..],
        &["--router-root", "/tmp/host-root", "restart"][..],
        &[
            "status",
            "--router-root",
            "/tmp/host-root",
            "--require-debug-isolation",
        ][..],
        &["router", "restart", "--router-root", "/tmp/host-root"][..],
        &["app-server", "restart", "--router-root", "/tmp/host-root"][..],
    ] {
        let parsed = HostCommand::parse(args.iter().map(OsString::from).collect())
            .unwrap_or_else(|error| panic!("expected global flags to parse for {args:?}: {error}"));
        assert_eq!(parsed.router_root(), Some(Path::new("/tmp/host-root")));
    }

    // Foreground `host` typo alongside a valid start-only flag must not emit subcommand guidance.
    let typo_error = HostCommand::parse(
        ["--port", "9999", "--bogus"]
            .into_iter()
            .map(OsString::from)
            .collect(),
    )
    .expect_err("unknown flag on foreground host must fail");
    assert!(typo_error.contains("--bogus"), "{typo_error}");
    assert!(
        !typo_error.contains("Start-only host option") && !typo_error.contains("settings.jsonc"),
        "foreground typo should not emit subcommand guidance: {typo_error}"
    );
}

#[test]
fn retired_harness_accounts_flag_is_rejected_for_every_host_action() {
    let expected = "--harness-accounts-v2 has been retired; remove --harness-accounts-v2 and re-run without it.";
    for args in [
        &["--harness-accounts-v2"][..],
        &["--harness-accounts-v2=true"],
        &["--harness-accounts-v2=false"],
        // Legacy pre-Step-1 upgrade re-exec argv shape from host_replacement_command.
        &[
            "--router-root",
            "/tmp/host-root",
            "--port",
            "19741",
            "--harness-accounts-v2",
        ],
        &["status", "--harness-accounts-v2"],
        &["--harness-accounts-v2", "status"],
        &["stop", "--harness-accounts-v2"],
        &["--harness-accounts-v2", "stop"],
        &["restart", "--harness-accounts-v2"],
        &["--harness-accounts-v2", "restart"],
        &["router", "restart", "--harness-accounts-v2"],
        &["app-server", "restart", "--harness-accounts-v2"],
        &["app-server", "update", "--harness-accounts-v2"],
    ] {
        let error = HostCommand::parse(args.iter().map(OsString::from).collect()).unwrap_err();
        assert_eq!(error, expected, "args={args:?}");
    }
    let help = HostCommand::parse(vec!["--help".into()]).unwrap_err();
    assert!(!help.contains("--harness-accounts-v2"), "{help}");
}

#[test]
fn claude_sdk_path_is_start_only_and_cannot_be_mixed_with_acp() {
    let parse = |args: &[&str]| HostCommand::parse(args.iter().map(OsString::from).collect());
    let command = parse(&["--claude-sdk-path", "/opt/sdk path/sdk.mjs"]).unwrap();
    let launches = external_provider_launches(&command).unwrap();
    assert_eq!(
        launches[0].launch.environment,
        vec![(
            "SWITCHBOARD_CLAUDE_SDK_PATH".into(),
            "/opt/sdk path/sdk.mjs".into()
        )]
    );
    assert!(
        parse(&[
            "--claude-sdk-path",
            "/sdk",
            "--claude-acp-executable",
            "/acp"
        ])
        .is_err()
    );
    for args in [
        ["status", "--claude-sdk-path", "/sdk"],
        ["--claude-sdk-path", "/sdk", "restart"],
    ] {
        assert!(parse(&args).unwrap_err().contains("--claude-sdk-path"));
    }
}
