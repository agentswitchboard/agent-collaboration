//! Isolated Claude profile homes, local credential custody and per-door session fences.
//!
//! This crate owns every `CLAUDE_CONFIG_DIR` directory, every Claude CLI probe and
//! every launch-environment decision. The Host only wires it and copies the
//! resulting pure-data launch specification onto a provider launch.
#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

mod adapter;
mod api_key;
mod auth_status;
mod cli_port;
pub use cli_port::ClaudeBrowserLogin;
mod error;
mod launch_spec;
mod lifecycle;
mod managed_pool;
mod profile_compiler;
mod profile_directory;
mod quota;
mod runtime_rate_limit;
mod sealed_credential;
mod session_coordinator;
mod setup_token;
#[cfg(test)]
mod test_fixtures;

pub use adapter::ClaudeAccountAdapter;
pub use api_key::{API_KEY_KIND, API_KEY_SCHEMA_REVISION};
pub use auth_status::{ClaudeAuthStatus, map_auth_status, parse_claude_auth_status_json};
pub use cli_port::{ClaudeCliFuture, ClaudeCliPort, NativeClaudeCli};
pub use error::ClaudeAdapterError;
pub use launch_spec::{
    ANTHROPIC_API_KEY_ENV, ANTHROPIC_AUTH_TOKEN_ENV, ANTHROPIC_BASE_URL_ENV,
    CLAUDE_CODE_OAUTH_TOKEN_ENV, CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST_ENV, CLAUDE_CONFIG_DIR_ENV,
    ClaudeLaunchAuth, ClaudeLaunchSpec, STRIPPED_LAUNCH_ENV, assert_no_bare_flag,
};
pub use lifecycle::{
    ClaudeDoorLifecycleOwner, ClaudeEpochLivenessHandle, ClaudeSessionFences, LaunchPurpose,
};
pub use managed_pool::{
    ClaudeCreateTicket, ClaudeLoadTicket, ClaudeManagedAccounts, ClaudeManagedPool,
    ClaudePoolError, ClaudePoolFuture, ClaudeWorkerDoor, ClaudeWorkerSpawner, StartedClaudeWorker,
};
pub use profile_directory::{ClaudeDirectoryLockGuard, ClaudeHomeManager, ClaudeProfileHome};
pub use quota::{ClaudeRateLimitRejection, parse_claude_usage_json, rate_limit_health};
pub(crate) use runtime_rate_limit::claude_model_limit_named;
pub use runtime_rate_limit::{
    CLAUDE_RATE_LIMIT_META_KEY, claude_model_limit_id, parse_claude_rate_limit_info,
    parse_claude_usage_update_rate_limit,
};
pub use session_coordinator::{
    ClaudeQuotaReport, ClaudeQuotaSink, ClaudeSessionCoordinator, ClaudeSessionPool,
    PreparedClaudeSession, claude_owner_scope,
};
pub use setup_token::{SETUP_TOKEN_KIND, SETUP_TOKEN_SCHEMA_REVISION};
/// Door states returned by `ClaudeSessionCoordinator::door_state`.
pub use switchboard_account_machines::RuntimeState;

/// Compile the local Claude profile under its directory lock without opening credential custody.
pub fn prepare_profile_home(
    router_root: &std::path::Path,
    default_home: std::path::PathBuf,
    profile: &switchboard_account_contracts::AccountProfile,
) -> Result<ClaudeProfileHome, ClaudeAdapterError> {
    ClaudeHomeManager::for_router_root(router_root, default_home)?.prepare_profile_home(profile)
}

/// Sync a managed Claude home under its profile lock and return each workspace's result.
pub async fn sync_profile_home(
    router_root: &std::path::Path,
    default_home: std::path::PathBuf,
    profile: &switchboard_account_contracts::AccountProfile,
    end: switchboard_account_contracts::WaitEnd,
    clock: &dyn router_clock::RuntimeClock,
) -> Result<switchboard_workspace_extensions::skill_projection::WorkspaceResults, ClaudeAdapterError>
{
    let sync = ClaudeHomeManager::for_router_root(router_root, default_home)?
        .sync_profile_with_retry(profile, end, clock)
        .await?;
    Ok(sync.workspaces)
}
