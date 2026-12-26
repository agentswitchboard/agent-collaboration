//! Portable account vocabulary and asynchronous ports. Only the adapter owns I/O.
#![deny(clippy::wildcard_enum_match_arm)]

mod sign_in;
pub use sign_in::*;
mod hooks;
mod onboarding;
mod policy;
mod ports;
mod principal;
mod profile;
mod projection;
mod quota;
mod status;
mod worker_fences;
mod workspace_manifest;

pub use hooks::*;
pub use onboarding::*;
pub use policy::*;
pub use ports::*;
pub use principal::*;
pub use profile::*;
pub use projection::*;
pub use quota::*;
pub use status::*;
pub use worker_fences::*;
pub use workspace_manifest::WorkspacePluginManifest;
