//! Isolated Antigravity (`agy`) profile homes, sealed Gemini API keys and per-door
//! session fences.
//!
//! This crate owns every managed Antigravity `HOME`, every `agy` probe and every
//! launch-environment decision. The Host only wires it and copies the resulting
//! pure-data launch specification onto a provider launch. It never extracts the
//! official CLI's Google OAuth tokens: `agy` keeps them inside the isolated home.
#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

mod acp_settings;
mod adapter;
mod api_key;
mod atomic_file;
mod auth_status;
mod cli_port;
mod clock;
mod error;
mod launch_spec;
mod lifecycle;
mod principal_binding;
mod profile_directory;
mod quota;
mod rfc3339;
mod session_coordinator;
pub use session_coordinator::{AntigravitySessionCoordinator, AntigravitySessionPool};
pub use switchboard_account_machines::RuntimeState;
#[cfg(test)]
mod test_fixtures;

pub use acp_settings::{ACP_OUTBOUND_PERMISSION, is_router_mcp_cache_name};
pub use adapter::AntigravityAccountAdapter;
pub use api_key::{
    GEMINI_API_KEY_HARNESS_TAG, GEMINI_API_KEY_KIND, GEMINI_API_KEY_SCHEMA_REVISION,
};
pub use auth_status::{map_agy_auth_status, parse_agy_login_status};
pub use cli_port::{AntigravityCliFuture, AntigravityCliPort, NativeAntigravityCli};
pub use clock::{AntigravityClock, ClockSleep};
pub use error::AntigravityAdapterError;
pub use launch_spec::{
    AGY_FORCE_FILE_TOKEN_STORAGE_ENV, AntigravityCredentialSource, AntigravityLaunchSpec,
    CommercialDeliveryKind, GATEWAY_BASE_URL_ENV, GEMINI_API_KEY_ENV,
    GOOGLE_APPLICATION_CREDENTIALS_ENV, HOME_ENV, LAUNCH_ENV_ALLOWLIST, STRIPPED_ENV_PREFIXES,
    STRIPPED_LAUNCH_ENV, filter_launch_allowlist, is_stripped_variable,
};
pub use lifecycle::{AntigravityDoorLifecycleOwner, AntigravityEpochLivenessHandle};
pub use profile_directory::{
    AntigravityDirectoryLockGuard, AntigravityHomeManager, AntigravityProfileHome,
    relative_path_between,
};
pub use quota::parse_agy_usage_json;
pub use rfc3339::parse_rfc3339_unix_ms;
