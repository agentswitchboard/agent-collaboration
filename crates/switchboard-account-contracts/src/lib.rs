//! Portable account vocabulary and asynchronous ports. Only the adapter owns I/O.
#![deny(clippy::wildcard_enum_match_arm)]

mod custody;
mod home;
mod hooks;
mod onboarding;
mod policy;
mod ports;
mod principal;
mod profile;
mod projection;
mod quota;

pub use custody::*;
pub use home::*;
pub use hooks::*;
pub use onboarding::*;
pub use policy::*;
pub use ports::*;
pub use principal::*;
pub use profile::*;
pub use projection::*;
pub use quota::*;
