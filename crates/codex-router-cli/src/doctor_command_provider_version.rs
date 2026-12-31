//! Compare the discovered Claude Agent SDK package with the release this Router qualifies.

use std::cmp::Ordering;

use codex_router_host::QUALIFIED_CLAUDE_SDK_VERSION;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProviderVersionStatus {
    Qualified,
    Outdated,
    UnqualifiedNewer,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClaudeSdkVersionReport {
    pub installed_version: Option<String>,
    pub qualified_version: &'static str,
    pub status: ProviderVersionStatus,
    pub warning: Option<String>,
}

pub(super) fn classify_claude_sdk_version(
    installed_version: Option<String>,
) -> ClaudeSdkVersionReport {
    let qualified_version = QUALIFIED_CLAUDE_SDK_VERSION;
    let status = match (
        installed_version.as_deref().and_then(release_numbers),
        release_numbers(qualified_version),
    ) {
        (Some(installed), Some(qualified)) => match installed.cmp(&qualified) {
            Ordering::Equal => ProviderVersionStatus::Qualified,
            Ordering::Less => ProviderVersionStatus::Outdated,
            Ordering::Greater => ProviderVersionStatus::UnqualifiedNewer,
        },
        _ => ProviderVersionStatus::Unknown,
    };
    let installed = installed_version.as_deref().unwrap_or("unknown");
    let issue = match status {
        ProviderVersionStatus::Qualified => None,
        ProviderVersionStatus::Outdated => Some(format!(
            "Claude Agent SDK {installed} is older than the required {qualified_version}."
        )),
        ProviderVersionStatus::UnqualifiedNewer => Some(format!(
            "Claude Agent SDK {installed} is newer than the qualified {qualified_version}."
        )),
        ProviderVersionStatus::Unknown => {
            Some("Could not confirm a Claude Agent SDK release.".to_owned())
        }
    };
    let warning = issue.map(|issue| format!(
        "{issue} Run pnpm add -g @anthropic-ai/claude-agent-sdk@{qualified_version} or set providers.claude.sdkPath in settings.jsonc to the qualified SDK."
    ));
    ClaudeSdkVersionReport {
        installed_version,
        qualified_version,
        status,
        warning,
    }
}

/// Only plain major.minor.patch releases are qualified.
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
