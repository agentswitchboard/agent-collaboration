//! Isolated Antigravity (`agy`) profile homes, sealed Gemini API keys and per-door
//! session fences.
//!
//! Each profile owns an isolated Gemini directory. The CLI manages its OAuth
//! tokens there, while API-key profiles authenticate over the ACP connection.
#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

mod acp_settings;
mod adapter;
mod api_key;
mod atomic_file;
mod auth_status;
mod cli_port;
pub use cli_port::AntigravityBrowserLogin;
mod clock;
mod conversation_wal;
pub use conversation_wal::{ConversationCheckpointError, quiesce_conversation_wal};
mod error;
mod launch_spec;
mod lifecycle;
mod profile_compiler;
mod profile_directory;
mod quota;
mod rfc3339;
mod session_coordinator;
mod skill_frontmatter;
pub use session_coordinator::AntigravitySessionCoordinator;
pub use switchboard_account_machines::RuntimeState;
#[cfg(test)]
mod test_fixtures;

pub use acp_settings::ACP_OUTBOUND_PERMISSION;
pub use adapter::AntigravityAccountAdapter;
pub use api_key::{
    GEMINI_API_KEY_HARNESS_TAG, GEMINI_API_KEY_KIND, GEMINI_API_KEY_SCHEMA_REVISION,
};
pub use auth_status::{map_agy_auth_status, parse_agy_login_status};
pub use cli_port::{AntigravityCliFuture, AntigravityCliPort, NativeAntigravityCli};
pub use clock::{AntigravityClock, ClockSleep};
pub use error::AntigravityAdapterError;
pub use launch_spec::{
    AGY_FORCE_FILE_TOKEN_STORAGE_ENV, AntigravityLaunchSpec, GEMINI_API_KEY_ENV,
    STRIPPED_LAUNCH_ENV, SignedOutLaunch, signed_out_launch,
};
pub use lifecycle::{
    AntigravityDoorLifecycleOwner, AntigravityEpochLivenessHandle, AntigravityLifecycleFences,
};
pub use profile_directory::{
    AntigravityDirectoryLockGuard, AntigravityHomeManager, AntigravityProfileHome,
};
pub use quota::parse_agy_usage_json;
pub use rfc3339::parse_rfc3339_unix_ms;

/// Compile the local Gemini profile under its directory lock without opening credential custody.
pub fn prepare_profile_home(
    router_root: &std::path::Path,
    default_home: std::path::PathBuf,
    profile: &switchboard_account_contracts::AccountProfile,
) -> Result<AntigravityProfileHome, AntigravityAdapterError> {
    adapter::check_profile(profile)?;
    AntigravityHomeManager::for_router_root(router_root, default_home)?
        .prepare_profile_home(profile)
}

/// Sync a managed Gemini home under its profile lock and return each workspace's result.
pub async fn sync_profile_home(
    router_root: &std::path::Path,
    default_gemini_dir: std::path::PathBuf,
    router: Option<switchboard_harness_baseline::RouterEndpoints>,
    profile: &switchboard_account_contracts::AccountProfile,
    end: switchboard_account_contracts::WaitEnd,
    clock: &dyn AntigravityClock,
) -> Result<
    switchboard_workspace_extensions::skill_projection::WorkspaceResults,
    AntigravityAdapterError,
> {
    let sync = AntigravityHomeManager::for_router_root(router_root, default_gemini_dir)?
        .with_router(router)
        .sync_profile_with_retry(profile, end, clock)
        .await?;
    Ok(sync.workspaces)
}
