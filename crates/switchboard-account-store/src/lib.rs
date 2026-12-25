//! Machine-local profile and quota observation storage.
#![deny(clippy::wildcard_enum_match_arm)]
mod profiles;
mod projections;
mod records;
mod rows;
mod store;

pub use records::{AccountInventory, ProfileProjection};
pub use store::{AccountStore, AccountStoreError, HARNESS_ACCOUNTS_DATABASE};

#[cfg(test)]
mod prune_test;
