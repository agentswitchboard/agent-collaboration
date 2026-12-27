//! Codex profile homes, account RPCs and per-door session fences.
#![deny(clippy::wildcard_enum_match_arm)]
mod error;
mod profile_compiler;
mod profile_config;
mod profile_directory;
pub use error::CodexAdapterError;
pub use profile_directory::{
    CodexHomeManager, DirectoryLockGuard, LockedProfileHome, ProfileHomeSpec, socket_path_for,
};
mod launch_spec;
pub mod wire;
pub use launch_spec::{CONFLICTING_ENVIRONMENT, CodexLaunchSpec, build_launch_spec};
mod api_key_login;
mod device_login;
pub use device_login::CodexDeviceLogin;
mod auth_file_watcher;
mod transport;
pub use auth_file_watcher::{
    AuthAdoptionOutcome, AuthFileFingerprint, read_auth_file_fingerprint,
    verify_auth_reload_adoption,
};
pub use transport::{
    CodexRpcTransport, CodexTransportConnector, UnixSocketCodexConnector, UnixSocketCodexTransport,
};
mod adapter;
mod lifecycle;
pub use adapter::CodexAccountAdapter;
pub use lifecycle::{AppServerLifecycleOwner, CodexEpochLivenessHandle, CodexLifecycleFences};
pub use switchboard_account_machines::{DoorAvailability, RuntimeState};
