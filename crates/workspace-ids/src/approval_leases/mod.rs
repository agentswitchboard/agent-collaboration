use serde::{Deserialize, Serialize};
use uuid::{Uuid, Variant};

use crate::{IdValidationError, UUID_V7_PATTERN};

pub(crate) fn parse_canonical_uuid_v7(
    value: String,
    field: &'static str,
) -> Result<String, IdValidationError> {
    let invalid = || IdValidationError { field };
    let parsed = Uuid::parse_str(&value).map_err(|_| invalid())?;
    if parsed.get_version_num() != 7
        || parsed.get_variant() != Variant::RFC4122
        || parsed.hyphenated().to_string() != value
    {
        return Err(invalid());
    }
    Ok(value)
}

macro_rules! approval_lease_identifiers {
    ($($(#[$attribute:meta])* $name:ident),+ $(,)?) => {
        $(
            #[derive(
                Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize,
                schemars::JsonSchema,
            )]
            #[serde(try_from = "String", into = "String")]
            #[schemars(extend("pattern" = UUID_V7_PATTERN))]
            $(#[$attribute])*
            pub struct $name(String);

            impl TryFrom<String> for $name {
                type Error = IdValidationError;
                fn try_from(value: String) -> Result<Self, Self::Error> {
                    parse_canonical_uuid_v7(value, stringify!($name)).map(Self)
                }
            }
            impl std::str::FromStr for $name {
                type Err = IdValidationError;
                fn from_str(value: &str) -> Result<Self, Self::Err> {
                    Self::try_from(value.to_owned())
                }
            }
            impl From<$name> for String {
                fn from(value: $name) -> Self {
                    value.0
                }
            }
            impl std::fmt::Display for $name {
                fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    formatter.write_str(&self.0)
                }
            }
            impl $name {
                #[must_use]
                pub fn as_str(&self) -> &str {
                    &self.0
                }
            }
        )+

        #[cfg(test)]
        pub(crate) fn assert_approval_lease_id_schemas() {
            $(
                let schema = schemars::schema_for!($name);
                assert_eq!(
                    schema.get("type").and_then(serde_json::Value::as_str),
                    Some("string"),
                    "{} schema type",
                    stringify!($name),
                );
                assert_eq!(
                    schema.get("pattern").and_then(serde_json::Value::as_str),
                    Some(UUID_V7_PATTERN),
                    "{} schema pattern",
                    stringify!($name),
                );
            )+
        }
    };
}

approval_lease_identifiers!(
    /// One non-renewable provider approval grant.
    #[cfg_attr(
        all(feature = "wire-export", not(target_arch = "wasm32")),
        derive(specta::Type)
    )]
    ApprovalGrantLeaseId,
    /// One grant countdown on a particular Router run.
    #[cfg_attr(
        all(feature = "wire-export", not(target_arch = "wasm32")),
        derive(specta::Type)
    )]
    ApprovalGrantLeaseActivationId,
);
