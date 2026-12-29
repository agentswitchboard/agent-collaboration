//! Rejects start-only Host CLI flags when a Host subcommand is invoked.

use super::{ClapHostCommand, HostAction};

const START_ONLY_HOST_FLAGS: &[&str] = &[
    "--harness-accounts-v2",
    "--owner-human-id",
    "--port",
    "--mcp-bind",
    "--remote-access",
    "--tailscale-https-port",
    "--provider-operation-retention-days",
    "--claude-sdk-path",
    "--claude-acp-executable",
    "--claude-acp-arguments",
    "--cursor-acp-executable",
    "--cursor-acp-arguments",
    "--antigravity-acp-executable",
    "--antigravity-acp-arguments",
];

pub(super) fn format_host_parse_error(error: clap::Error) -> String {
    if error.kind() == clap::error::ErrorKind::UnknownArgument
        && let Some(clap::error::ContextValue::String(offending)) =
            error.get(clap::error::ContextKind::InvalidArg)
        && let Some(flag) = matching_start_only_flag(offending)
    {
        return format!(
            "{error}\nStart-only host option ({flag}) cannot be passed to a host subcommand; stop and start `codex-router host` with that option, or edit settings.jsonc."
        );
    }
    error.to_string()
}

fn matching_start_only_flag(offending: &str) -> Option<&'static str> {
    START_ONLY_HOST_FLAGS.iter().copied().find(|flag| {
        offending == *flag
            || offending
                .strip_prefix(*flag)
                .is_some_and(|rest| rest.starts_with('=') || rest.starts_with(' '))
    })
}

pub(super) fn reject_start_only_flags_for_action(
    action: HostAction,
    parsed: &ClapHostCommand,
) -> Result<(), String> {
    let flags: Vec<&str> = [
        ("--owner-human-id", parsed.owner_human_id.is_some()),
        ("--harness-accounts-v2", parsed.harness_accounts_v2),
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
        ("--claude-sdk-path", parsed.claude_sdk_path.is_some()),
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
