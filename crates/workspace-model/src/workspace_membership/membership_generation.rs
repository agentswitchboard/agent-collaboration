//! The incarnation counter on one membership row. Internal to Central: it never
//! crosses the Person wire. Removed -> active reactivation takes the next value,
//! so an authorization pinned to an earlier incarnation cannot be revived.

use std::num::NonZeroU64;

/// JavaScript's `Number.MAX_SAFE_INTEGER`, the largest value both hosts carry exactly.
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// A membership generation in `1..=9_007_199_254_740_991`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct MembershipGeneration(NonZeroU64);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum MembershipGenerationError {
    /// A stored generation is zero, negative or beyond the safe integer range.
    #[error("stored membership generation {0} is outside 1..=9007199254740991")]
    OutOfRange(i64),
    /// Reactivating would pass the safe integer range; the membership stays removed.
    #[error("membership generation is exhausted")]
    Exhausted,
}

impl MembershipGeneration {
    /// A membership's first incarnation.
    pub const FIRST: Self = Self(NonZeroU64::MIN);

    /// Decode the stored `membership_generation` column.
    pub fn from_stored(stored: i64) -> Result<Self, MembershipGenerationError> {
        u64::try_from(stored)
            .ok()
            .filter(|value| *value <= MAX_SAFE_INTEGER)
            .and_then(NonZeroU64::new)
            .map(Self)
            .ok_or(MembershipGenerationError::OutOfRange(stored))
    }

    /// The value written to the stored column.
    #[must_use]
    pub const fn to_stored(self) -> i64 {
        // In range by construction: at most MAX_SAFE_INTEGER < i64::MAX.
        self.0.get().cast_signed()
    }

    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }

    /// The generation a removed membership takes when it becomes active again.
    pub fn next(self) -> Result<Self, MembershipGenerationError> {
        self.0
            .checked_add(1)
            .filter(|value| value.get() <= MAX_SAFE_INTEGER)
            .map(Self)
            .ok_or(MembershipGenerationError::Exhausted)
    }
}

#[cfg(test)]
#[path = "membership_generation_test.rs"]
mod tests;
