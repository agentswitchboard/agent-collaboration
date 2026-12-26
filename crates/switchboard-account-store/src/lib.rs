//! Machine-local profile and quota observation storage.
#![deny(clippy::wildcard_enum_match_arm)]
mod profiles;
mod projections;
mod records;
mod rows;
mod run_rate;
mod store;

pub use records::{AccountInventory, ProfileProjection};
pub use store::{AccountStore, AccountStoreError, HARNESS_ACCOUNTS_DATABASE};

#[cfg(test)]
mod prune_test;
#[cfg(test)]
mod run_rate_test;
#[cfg(test)]
mod store_test;
