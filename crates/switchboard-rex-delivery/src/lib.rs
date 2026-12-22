#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
pub mod cli_adapter;
mod composer_probe;
pub mod domain;
pub mod ports;
pub mod ps_incarnation;
pub mod registrar;
#[cfg(feature = "test-support")]
pub mod test_support;
pub mod worker;
