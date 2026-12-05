//! Checked scalars used in the session lifecycle protocol.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, SecondsFormat, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use zeroize::Zeroizing;

pub(super) const SESSION_SECRET_BYTES: usize = 32;

/// A central timestamp in the same fixed-width UTC millisecond form used for stored times.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
#[serde(try_from = "String", into = "String")]
#[schemars(extend("pattern" = r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}\.[0-9]{3}Z$"))]
pub struct SessionTime(String);

impl SessionTime {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for SessionTime {
    type Error = InvalidSessionTime;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let parsed = value
            .parse::<DateTime<Utc>>()
            .map_err(|_| InvalidSessionTime)?;
        if value.len() == 24 && parsed.to_rfc3339_opts(SecondsFormat::Millis, true) == value {
            Ok(Self(value))
        } else {
            Err(InvalidSessionTime)
        }
    }
}

impl From<SessionTime> for String {
    fn from(time: SessionTime) -> Self {
        time.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("session time must be fixed-width UTC with millisecond precision")]
pub struct InvalidSessionTime;

/// The 32-byte bearer secret, kept in its canonical wire spelling.
#[derive(Clone, JsonSchema)]
#[schemars(with = "String", extend("pattern" = "^[A-Za-z0-9_-]{42}[AEIMQUYcgkosw048]$"))]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    specta(transparent)
)]
pub struct SessionSecret(
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), specta(type = String))]
    Zeroizing<String>,
);

impl SessionSecret {
    #[must_use]
    pub fn from_bytes(bytes: &[u8; SESSION_SECRET_BYTES]) -> Self {
        Self(Zeroizing::new(URL_SAFE_NO_PAD.encode(bytes)))
    }

    #[must_use]
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for SessionSecret {
    type Error = InvalidSessionSecret;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let value = Zeroizing::new(value);
        if is_base64url_32(&value) {
            Ok(Self(value))
        } else {
            Err(InvalidSessionSecret)
        }
    }
}

impl fmt::Debug for SessionSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SessionSecret([REDACTED])")
    }
}

impl PartialEq for SessionSecret {
    fn eq(&self, other: &Self) -> bool {
        self.expose_secret() == other.expose_secret()
    }
}

impl Eq for SessionSecret {}

impl Serialize for SessionSecret {
    fn serialize<Encoder: Serializer>(
        &self,
        encoder: Encoder,
    ) -> Result<Encoder::Ok, Encoder::Error> {
        encoder.serialize_str(self.expose_secret())
    }
}

impl<'de> Deserialize<'de> for SessionSecret {
    fn deserialize<Decoder: Deserializer<'de>>(decoder: Decoder) -> Result<Self, Decoder::Error> {
        Self::try_from(String::deserialize(decoder)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("session secret must be 32 bytes encoded as unpadded base64url")]
pub struct InvalidSessionSecret;

/// A single-use 32-byte central grant authorizing one remote session creation
/// on its bound target machine and enrollment.
#[derive(Clone, JsonSchema)]
#[schemars(with = "String", extend("pattern" = "^[A-Za-z0-9_-]{42}[AEIMQUYcgkosw048]$"))]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    specta(transparent)
)]
pub struct SessionCreateGrant(
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), specta(type = String))]
    Zeroizing<String>,
);

impl SessionCreateGrant {
    #[must_use]
    pub fn from_bytes(bytes: &[u8; SESSION_SECRET_BYTES]) -> Self {
        Self(Zeroizing::new(URL_SAFE_NO_PAD.encode(bytes)))
    }

    #[must_use]
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for SessionCreateGrant {
    type Error = InvalidSessionCreateGrant;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let value = Zeroizing::new(value);
        if is_base64url_32(&value) {
            Ok(Self(value))
        } else {
            Err(InvalidSessionCreateGrant)
        }
    }
}

impl fmt::Debug for SessionCreateGrant {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SessionCreateGrant([REDACTED])")
    }
}

impl PartialEq for SessionCreateGrant {
    fn eq(&self, other: &Self) -> bool {
        self.expose_secret() == other.expose_secret()
    }
}

impl Eq for SessionCreateGrant {}

impl Serialize for SessionCreateGrant {
    fn serialize<Encoder: Serializer>(
        &self,
        encoder: Encoder,
    ) -> Result<Encoder::Ok, Encoder::Error> {
        encoder.serialize_str(self.expose_secret())
    }
}

impl<'de> Deserialize<'de> for SessionCreateGrant {
    fn deserialize<Decoder: Deserializer<'de>>(decoder: Decoder) -> Result<Self, Decoder::Error> {
        Self::try_from(String::deserialize(decoder)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("session create grant must be 32 bytes encoded as unpadded base64url")]
pub struct InvalidSessionCreateGrant;

fn is_base64url_32(text: &str) -> bool {
    let mut bytes = Zeroizing::new([0_u8; SESSION_SECRET_BYTES]);
    text.len() == 43 && URL_SAFE_NO_PAD.decode_slice(text, &mut *bytes) == Ok(SESSION_SECRET_BYTES)
}

#[cfg(test)]
#[path = "session_wire_values_test.rs"]
mod tests;
