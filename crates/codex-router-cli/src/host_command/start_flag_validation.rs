//! Rejects start-only Host CLI flags when a Host subcommand is invoked.

use std::ffi::OsString;

use super::{ClapHostCommand, HostAction};

const START_ONLY_HOST_FLAGS: &[&str] = &[
    "--owner-human-id",
    "--port",
    "--mcp-bind",
    "--remote-access",
    "--tailscale-https-port",
    "--provider-operation-retention-days",
    "--claude-acp-executable",
    "--claude-acp-arguments",
    "--cursor-acp-executable",
    "--cursor-acp-arguments",
    "--antigravity-acp-executable",
    "--antigravity-acp-arguments",
];

pub(super) fn format_host_parse_error(argv: &[OsString], error: clap::Error) -> String {
    if error.kind() == clap::error::ErrorKind::UnknownArgument {
        let matched: Vec<&str> = START_ONLY_HOST_FLAGS
            .iter()
            .copied()
            .filter(|flag| {
                argv.iter().skip(1).any(|arg| {
                    arg.to_str().is_some_and(|text| {
                        text == *flag
                            || text
                                .strip_prefix(*flag)
                                .is_some_and(|rest| rest.starts_with('='))
                    })
                })
            })
            .collect();
        if !matched.is_empty() {
            return format!(
                "{error}\nStart-only host option(s) ({}) cannot be passed to a host subcommand; stop and start `codex-router host` with those options, or edit settings.jsonc.",
                matched.join(", ")
            );
        }
    }
    error.to_string()
}

pub(super) fn reject_start_only_flags_for_action(
    action: HostAction,
    parsed: &ClapHostCommand,
) -> Result<(), String> {
    let flags: Vec<&str> = [
        ("--owner-human-id", parsed.owner_human_id.is_some()),
        ("--port", parsed.port.is_some()),
        ("--mcp-bind", parsed.mcp_bind.is_some()),
        ("--remote-access", parsed.remote_access.is_some()),
        (
            "--tailscale-https-port",
            parsed.tailscale_https_port.is_some(),
        ),
        (
            "--provider-operation-retention-days",
            parsed.provider_operation_retention_days.is_some(),
        ),
        (
            "--claude-acp-executable",
            parsed.claude_acp_executable.is_some(),
        ),
        (
            "--claude-acp-arguments",
            !parsed.claude_acp_arguments.is_empty(),
        ),
        (
            "--cursor-acp-executable",
            parsed.cursor_acp_executable.is_some(),
        ),
        (
            "--cursor-acp-arguments",
            !parsed.cursor_acp_arguments.is_empty(),
        ),
        (
            "--antigravity-acp-executable",
            parsed.antigravity_acp_executable.is_some(),
        ),
        (
            "--antigravity-acp-arguments",
            !parsed.antigravity_acp_arguments.is_empty(),
        ),
    ]
    .into_iter()
    .filter_map(|(flag, set)| set.then_some(flag))
    .collect();
    if flags.is_empty() {
        return Ok(());
    }
    Err(format!(
        "`codex-router host {}` does not accept start-only option(s): {}; stop and start `codex-router host` with those options, or edit settings.jsonc.",
        action.display_name(),
        flags.join(", ")
    ))
}
