use super::ArgumentParser;
use super::CliCommand;
use super::ServeCommand;
use std::ffi::OsString;
use std::path::PathBuf;

#[test]
fn documented_top_level_subcommands_match_the_router_parser() {
    let table: std::collections::BTreeMap<String, Vec<String>> = serde_json::from_str(
        include_str!("../../../verification/tooling/cli-subcommands.json"),
    )
    .expect("CLI subcommand table should be a JSON map");
    let (_, parser) = include_str!("cli_argument_parsing.rs")
        .split_once("fn parse_after_binary(")
        .expect("entrypoint for top-level command dispatch");
    let (_, dispatch) = parser
        .split_once("match command.as_str() {\n")
        .expect("top-level command match");
    let (arms, _) = dispatch
        .split_once("\n        }\n")
        .expect("end of the top-level command match");

    // The documented vocabulary covers all platform branches and bare aliases.
    // Nested subcommands and option spellings are validated by their own parsers.
    let mut commands = Vec::new();
    for line in arms.lines() {
        let Some(arm) = line.strip_prefix("            ") else {
            continue;
        };
        if arm.starts_with(' ') {
            continue;
        }
        let Some((pattern, _)) = arm.split_once(" =>") else {
            continue;
        };
        if pattern == "unknown" {
            continue;
        }
        for alternative in pattern.split(" | ") {
            let name = alternative
                .strip_prefix('"')
                .and_then(|literal| literal.strip_suffix('"'))
                .expect("top-level command match uses literal alternatives");
            if !name.starts_with('-') {
                commands.push(name);
            }
        }
    }
    commands.sort_unstable();

    assert_eq!(commands, table["codex-router"]);
}

/// An agent runs these as they stand there, with an ID of its own for each `<…>`.
#[test]
fn every_command_of_this_program_in_the_skill_is_one_that_it_takes() {
    let mut seen = Vec::new();
    for file in switchboard_agent_skill::SKILLS
        .iter()
        .flat_map(|skill| skill.files)
    {
        let text = file.text.replace("\\\n", " ");
        // Inline code stands between two such signs, a block's command on a line of its own.
        for command in text.split(['`', '\n']).map(str::trim) {
            if !command.starts_with("codex-router ") {
                continue;
            }
            let words = command.split_whitespace().map(|word| {
                if word.starts_with('<') {
                    "019f0000-0000-7000-8000-000000002530".into()
                } else {
                    OsString::from(word)
                }
            });
            if let Err(error) = CliCommand::parse(words) {
                panic!("{}: `{command}`: {error}", file.path);
            }
            seen.push(command.to_owned());
        }
    }
    assert!(
        seen.iter()
            .any(|command| command.starts_with("codex-router session admit --approval-id")),
        "{seen:?}"
    );
}

#[test]
fn serve_session_pin_idle_ttl_defaults_to_75_minutes_and_accepts_override() {
    let mut default_parser = ArgumentParser::new(Vec::new());
    let default_command = ServeCommand::parse(&mut default_parser)
        .unwrap_or_else(|error| panic!("default serve command should parse: {error}"));
    assert_eq!(default_command.session_pin_idle_ttl_seconds, 75 * 60);

    let arguments = [
        OsString::from("--session-pin-idle-ttl-seconds"),
        OsString::from("1800"),
    ];
    let mut configured_parser = ArgumentParser::new(arguments.into());
    let configured_command = ServeCommand::parse(&mut configured_parser)
        .unwrap_or_else(|error| panic!("configured serve command should parse: {error}"));
    assert_eq!(configured_command.session_pin_idle_ttl_seconds, 1_800);
}

#[test]
fn serve_session_pin_idle_ttl_rejects_zero_during_parse() {
    let arguments = [
        OsString::from("--session-pin-idle-ttl-seconds"),
        OsString::from("0"),
    ];
    let mut parser = ArgumentParser::new(arguments.into());
    let error = ServeCommand::parse(&mut parser)
        .expect_err("session pin idle TTL must be greater than zero");

    assert!(matches!(
        error,
        super::CliError::ZeroNumericOption {
            option: "--session-pin-idle-ttl-seconds",
            value
        } if value == "0"
    ));
}

#[test]
fn serve_quota_refresh_interval_accepts_values_above_three_hundred_seconds() {
    for (value, expected) in [("300", 300), ("400", 400)] {
        let arguments = [
            OsString::from("--quota-refresh-interval-seconds"),
            OsString::from(value),
        ];
        let mut parser = ArgumentParser::new(arguments.into());
        let command = ServeCommand::parse(&mut parser)
            .unwrap_or_else(|error| panic!("interval should parse: {error}"));
        assert_eq!(command.quota_refresh_interval_seconds, expected);
    }
}

#[test]
fn serve_claude_five_hour_reserve_percent_defaults_and_accepts_one_through_ninety_nine() {
    let mut default_parser = ArgumentParser::new(Vec::new());
    let default_command = ServeCommand::parse(&mut default_parser)
        .unwrap_or_else(|error| panic!("default serve command should parse: {error}"));
    assert_eq!(default_command.claude_five_hour_reserve_percent.get(), 95);

    for (value, expected) in [("1", 1), ("99", 99), ("90", 90)] {
        let arguments = [
            OsString::from("--claude-five-hour-reserve-percent"),
            OsString::from(value),
        ];
        let mut parser = ArgumentParser::new(arguments.into());
        let command = ServeCommand::parse(&mut parser)
            .unwrap_or_else(|error| panic!("serve percent should parse: {error}"));
        assert_eq!(command.claude_five_hour_reserve_percent.get(), expected);
    }
}

#[test]
fn serve_claude_five_hour_reserve_percent_rejects_values_outside_supported_range() {
    for value in ["0", "100", "101"] {
        let arguments = [
            OsString::from("--claude-five-hour-reserve-percent"),
            OsString::from(value),
        ];
        let mut parser = ArgumentParser::new(arguments.into());
        let error = ServeCommand::parse(&mut parser)
            .expect_err("Claude reserve percent must be between 1 and 99");

        assert!(matches!(
            error,
            super::CliError::NumericOptionOutOfRange {
                option: "--claude-five-hour-reserve-percent",
                value: parsed_value,
                minimum: 1,
                maximum: 99,
            } if parsed_value == value
        ));
    }
}

#[test]
fn mcp_stdio_bridge_parses_optional_re2_and_bearer_token_file() {
    let parsed = CliCommand::parse([
        OsString::from("mcp-stdio-bridge"),
        OsString::from("--re2-schema-patterns"),
        OsString::from("--url"),
        OsString::from("http://127.0.0.1:18788/mcp/session"),
        OsString::from("--bearer-token-file"),
        OsString::from("/var/tmp/mcp-tokens/session.token"),
    ])
    .expect("bridge arguments parse");

    assert_eq!(
        parsed,
        CliCommand::McpStdioBridge {
            url: "http://127.0.0.1:18788/mcp/session".to_owned(),
            re2_schema_patterns: true,
            bearer_token_file: Some(PathBuf::from("/var/tmp/mcp-tokens/session.token")),
        }
    );

    let duplicate = CliCommand::parse([
        OsString::from("mcp-stdio-bridge"),
        OsString::from("--url"),
        OsString::from("http://127.0.0.1:18788/mcp/session"),
        OsString::from("--bearer-token-file"),
        OsString::from("/tmp/a"),
        OsString::from("--bearer-token-file"),
        OsString::from("/tmp/b"),
    ]);
    assert!(matches!(
        duplicate,
        Err(super::CliError::McpStdioBridgeUsage)
    ));
}

#[cfg(debug_assertions)]
#[test]
fn serve_debug_claude_upstream_override_requires_isolation_marker() {
    let arguments = [
        OsString::from("--debug-claude-upstream-base-url"),
        OsString::from("http://127.0.0.1:18888"),
    ];
    let mut parser = ArgumentParser::new(arguments.into());
    let error = ServeCommand::parse(&mut parser)
        .expect_err("debug endpoint override requires isolated debug serve mode");
    assert!(matches!(
        error,
        super::CliError::MissingOption {
            option: "--require-debug-isolation"
        }
    ));

    let arguments = [
        OsString::from("--require-debug-isolation"),
        OsString::from("--debug-claude-upstream-base-url"),
        OsString::from("http://127.0.0.1:18888"),
    ];
    let mut parser = ArgumentParser::new(arguments.into());
    let command = ServeCommand::parse(&mut parser)
        .expect("isolated debug serve accepts the debug Claude endpoint override");
    assert_eq!(
        command.debug_claude_upstream_base_url.as_deref(),
        Some("http://127.0.0.1:18888")
    );
    assert!(command.require_debug_isolation);
    assert_eq!(
        command.upstream_base_url,
        super::super::DEFAULT_CHATGPT_BACKEND_BASE_URL
    );
}

#[cfg(not(debug_assertions))]
#[test]
fn release_serve_does_not_expose_debug_claude_override_options() {
    for arguments in [
        vec![OsString::from("--require-debug-isolation")],
        vec![
            OsString::from("--debug-claude-upstream-base-url"),
            OsString::from("http://127.0.0.1:18888"),
        ],
    ] {
        let mut parser = ArgumentParser::new(arguments);
        let error = ServeCommand::parse(&mut parser)
            .expect_err("release serve does not accept debug Claude override options");
        assert!(matches!(error, super::CliError::UnknownOption { .. }));
    }
}
