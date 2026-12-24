//! Isolated Claude profile homes, setup-token custody and per-door session fences.
//!
//! This crate owns every `CLAUDE_CONFIG_DIR` directory, every Claude CLI probe and
//! every launch-environment decision. The Host only wires it and copies the
//! resulting pure-data launch specification onto a provider launch.
#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

mod adapter;
mod auth_status;
mod cli_port;
mod error;
mod launch_spec;
mod lifecycle;
mod managed_pool;
mod profile_directory;
mod quota;
mod runtime_rate_limit;
mod session_coordinator;
mod setup_token;
#[cfg(test)]
mod test_fixtures;

pub use adapter::ClaudeAccountAdapter;
pub use auth_status::{ClaudeAuthStatus, map_auth_status, parse_claude_auth_status_json};
pub use cli_port::{ClaudeCliFuture, ClaudeCliPort, NativeClaudeCli};
pub use error::ClaudeAdapterError;
pub use launch_spec::{
    ANTHROPIC_API_KEY_ENV, ANTHROPIC_AUTH_TOKEN_ENV, ANTHROPIC_BASE_URL_ENV,
    CLAUDE_CODE_OAUTH_TOKEN_ENV, CLAUDE_CONFIG_DIR_ENV, ClaudeCredentialSource, ClaudeLaunchSpec,
    CommercialDeliveryKind, LAUNCH_ENV_ALLOWLIST, STRIPPED_LAUNCH_ENV, assert_no_bare_flag,
    filter_launch_allowlist,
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
pub use setup_token::{SETUP_TOKEN_HARNESS_TAG, SETUP_TOKEN_KIND, SETUP_TOKEN_SCHEMA_REVISION};
/// Door states returned by `ClaudeSessionCoordinator::door_state`.
pub use switchboard_account_machines::RuntimeState;
