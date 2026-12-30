//! Display metadata reported by the attached Mac. A folder here is a label,
//! never authority to open a path on another machine.

#[derive(Debug, thiserror::Error)]
#[error("{field} must contain 1 to {limit} UTF-8 bytes and no control characters")]
pub struct InvalidSessionMetadata {
    field: &'static str,
    limit: usize,
}

macro_rules! session_display_text {
    ($name:ident, $field:literal, $limit:literal) => {
        #[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
        #[serde(try_from = "String", into = "String")]
        #[schemars(extend("minLength" = 1, "x-maxUtf8Bytes" = $limit, "pattern" = r"^[^\u0000-\u001f\u007f-\u009f]+$"))]
        #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
        pub struct $name(String);

        impl TryFrom<String> for $name {
            type Error = InvalidSessionMetadata;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                if value.is_empty() || value.len() > $limit || value.chars().any(char::is_control) {
                    return Err(InvalidSessionMetadata { field: $field, limit: $limit });
                }
                Ok(Self(value))
            }
        }

        impl std::str::FromStr for $name {
            type Err = InvalidSessionMetadata;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                value.to_owned().try_into()
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl $name {
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
    };
}

session_display_text!(SessionWorkingFolder, "workingFolder", 4096);
session_display_text!(SessionSummaryText, "summary", 1024);
