//! Real Router contract checks against the shared ACP readers.

/// The shared owning-check registry (`src/owned_contract_checks.rs`), compiled here from the same
/// source: an integration test cannot turn on its own package's `test-support` feature.
#[path = "../../src/owned_contract_checks.rs"]
mod owned_contract_checks;

mod owned_contract_checks_real_owners;

#[cfg(unix)]
mod chat_migration;
#[cfg(unix)]
mod topology_a_merge;
