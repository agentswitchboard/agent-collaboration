//! Migration registries shared by the native and Worker hosts.
#![forbid(unsafe_code)]

pub mod workspace_migrations;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "upgrades/notice_upgrade_test.rs"]
mod notice_upgrade_test;
