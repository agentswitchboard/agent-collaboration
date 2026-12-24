//! Portable account vocabulary and asynchronous ports. Only the adapter owns I/O.
#![deny(clippy::wildcard_enum_match_arm)]

mod custody;
mod held_vault;
mod home;
mod hooks;
mod onboarding;
mod policy;
mod ports;
mod principal;
mod profile;
mod projection;
mod quota;
mod status;

pub use custody::*;
pub use held_vault::HeldVaultCustodyPort;
pub use home::*;
pub use hooks::*;
pub use onboarding::*;
pub use policy::*;
pub use ports::*;
pub use principal::*;
pub use profile::*;
pub use projection::*;
pub use quota::*;
pub use status::*;
