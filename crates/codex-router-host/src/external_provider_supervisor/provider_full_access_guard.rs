//! Re-exports the full-access mode guard from `collaboration-contracts` so Host
//! composition stays thin and never duplicates domain policy (R004).

pub(super) use collaboration_contracts::{FULL_ACCESS_REFUSAL, is_full_access_mode};

#[cfg(test)]
#[path = "provider_full_access_guard_test.rs"]
mod tests;
