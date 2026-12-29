//! Migration registries shared by the native and Worker hosts.
#![forbid(unsafe_code)]

pub mod workspace_migrations;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod notice_upgrade_test;
