//! One qualification event for each Claude launch, including managed workers.

use acp_provider_adapters::{
    ClaudeLaunchIdentity, ClaudeLaunchUnavailable, QUALIFIED_CLAUDE_ACP_VERSION,
};

// Keep the original startup target for existing log filters.
const LAUNCH_TARGET: &str = "codex_router_host::provider_startup_composition";

pub(crate) fn log_claude_launch_qualification(
    qualification: &Result<ClaudeLaunchIdentity, ClaudeLaunchUnavailable>,
) {
    match qualification {
        Ok(identity) => tracing::info!(
            target: LAUNCH_TARGET,
            node = %identity.node.display(), node_version = %identity.node_version,
            library = %identity.library.display(), sdk = %identity.sdk.display(),
            "qualified Claude ACP metadata launch"
        ),
        Err(reason) => tracing::warn!(
            target: LAUNCH_TARGET,
            ?reason,
            qualified_version = QUALIFIED_CLAUDE_ACP_VERSION,
            "Claude runs on an unqualified adapter"
        ),
    }
}

#[cfg(test)]
#[path = "claude_launch_log_test.rs"]
mod tests;
