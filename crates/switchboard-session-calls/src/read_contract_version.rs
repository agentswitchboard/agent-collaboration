//! The read-contract version a reader names on every read request.

use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};

/// A positive read-contract version. Whether the Router serves it is the Router's decision;
/// an unserved version is refused like any other refused request.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "u64", into = "u32")]
pub struct ReadContractVersion(NonZeroU32);

impl schemars::JsonSchema for ReadContractVersion {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ReadContractVersion".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"type": "integer", "minimum": 1, "maximum": u32::MAX})
    }
}

/// The checked read-contract version constructor returns this for a number it cannot hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ReadContractVersionError {
    #[error("read-contract version must be positive")]
    Zero,
    #[error("read-contract version exceeds the maximum u32 value")]
    OutOfRange,
}

impl ReadContractVersion {
    pub const V1: Self = Self(NonZeroU32::MIN);
    pub const V2: Self = Self(NonZeroU32::MIN.saturating_add(1));
    pub const V3: Self = Self(NonZeroU32::MIN.saturating_add(2));
    /// Version sent by the Router's own calls and published examples.
    pub const SERVED: Self = Self::V2;

    /// The Router and terminal client roll out independently for this release.
    #[must_use]
    pub const fn is_served(self) -> bool {
        matches!(self, Self::V1) || self.supports_v2()
    }

    #[must_use]
    pub const fn supports_v2(self) -> bool {
        matches!(self, Self::V2 | Self::V3)
    }

    #[must_use]
    pub const fn supports_v3(self) -> bool {
        matches!(self, Self::V3)
    }

    #[must_use]
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

impl TryFrom<u64> for ReadContractVersion {
    type Error = ReadContractVersionError;

    fn try_from(value: u64) -> Result<Self, Self::Error> {
        let value = u32::try_from(value).map_err(|_| ReadContractVersionError::OutOfRange)?;
        NonZeroU32::new(value)
            .map(Self)
            .ok_or(ReadContractVersionError::Zero)
    }
}

impl From<ReadContractVersion> for u32 {
    fn from(version: ReadContractVersion) -> Self {
        version.0.get()
    }
}
