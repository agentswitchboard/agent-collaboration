#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
pub mod binding_registry;
pub mod cli_adapter;
mod composer_probe;
mod delivery_reasons;
pub mod domain;
pub mod ports;
pub mod ps_incarnation;
pub mod registrar;
pub use registrar::LiveTerminalPresence;
mod styled_screen;
#[cfg(feature = "test-support")]
pub mod test_support;
pub mod worker;
