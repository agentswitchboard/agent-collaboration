//! How the installed Claude ACP adapter compares with the release this Router
//! qualifies, for `codex-router doctor`. Read-only: it reads `package.json`.

use std::{cmp::Ordering, path::Path};

use codex_router_host::{
    CLAUDE_ACP_PACKAGE_NAME, QUALIFIED_CLAUDE_ACP_VERSION, QUALIFIED_CLAUDE_SDK_VERSION,
    inspect_claude_acp_package_version,
};
use serde::Serialize;

/// The installed adapter against the qualified release.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProviderVersionStatus {
    /// Exactly the qualified release.
    Qualified,
    /// An older release than the qualified one.
    Outdated,
    /// A newer release this Router has not qualified yet.
    UnqualifiedNewer,
    /// No readable package version (a wrapper, a custom build, an odd version).
    Unknown,
}

/// What doctor reports about the installed Claude ACP adapter's version.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClaudeAcpVersionReport {
    pub installed_version: Option<String>,
    pub qualified_version: &'static str,
    pub status: ProviderVersionStatus,
    /// Set for every status except `Qualified`.
    pub warning: Option<String>,
}

/// Inspect the resolved Claude ACP executable's package version.
pub(crate) fn inspect_claude_acp_version(resolved_executable: &Path) -> ClaudeAcpVersionReport {
    classify_claude_acp_version(inspect_claude_acp_package_version(resolved_executable))
}

fn classify_claude_acp_version(installed_version: Option<String>) -> ClaudeAcpVersionReport {
    let pin = format!("pnpm add -g {CLAUDE_ACP_PACKAGE_NAME}@{QUALIFIED_CLAUDE_ACP_VERSION}");
    let status = installed_version
        .as_deref()
        .map_or(ProviderVersionStatus::Unknown, |installed| {
            match (
                release_numbers(installed),
                release_numbers(QUALIFIED_CLAUDE_ACP_VERSION),
            ) {
                (Some(installed), Some(qualified)) => match installed.cmp(&qualified) {
                    Ordering::Equal => ProviderVersionStatus::Qualified,
                    Ordering::Less => ProviderVersionStatus::Outdated,
                    Ordering::Greater => ProviderVersionStatus::UnqualifiedNewer,
                },
                _ => ProviderVersionStatus::Unknown,
            }
        });
    let installed = installed_version.as_deref().unwrap_or("unknown");
    let warning = match status {
        ProviderVersionStatus::Qualified => None,
        ProviderVersionStatus::Outdated => Some(format!(
            "{CLAUDE_ACP_PACKAGE_NAME} {installed} is older than the {QUALIFIED_CLAUDE_ACP_VERSION} this Router qualifies; Claude sessions start without the Router's qualified launch until it is upgraded: {pin}"
        )),
        ProviderVersionStatus::UnqualifiedNewer => Some(format!(
            "{CLAUDE_ACP_PACKAGE_NAME} {installed} is newer than the {QUALIFIED_CLAUDE_ACP_VERSION} this Router qualifies (acpProtocolRouter v1 with @anthropic-ai/claude-agent-sdk {QUALIFIED_CLAUDE_SDK_VERSION}); an unqualified adapter runs without the Router's OAuth route, work-roots settings and skill and model metadata until the Router qualifies it; pin the qualified release: {pin}"
        )),
        ProviderVersionStatus::Unknown => Some(format!(
            "could not read a {CLAUDE_ACP_PACKAGE_NAME} release version ({installed}) behind this executable; this Router qualifies {QUALIFIED_CLAUDE_ACP_VERSION}; to use it: {pin}"
        )),
    };
    ClaudeAcpVersionReport {
        installed_version,
        qualified_version: QUALIFIED_CLAUDE_ACP_VERSION,
        status,
        warning,
    }
}

/// `major.minor.patch` as numbers; `None` for anything else, including
/// pre-releases, which no qualification covers.
fn release_numbers(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.split('.').map(|part| {
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        part.parse::<u64>().ok()
    });
    let numbers = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(numbers)
}

#[cfg(test)]
#[path = "doctor_command_provider_version_test.rs"]
mod tests;
