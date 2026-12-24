//! Values validated at decode time, before a frame can reach a handler.
use uuid::{Uuid, Variant};

macro_rules! checked_text {
    ($name:ident,$valid:expr) => {
        #[derive(
            Clone,
            Eq,
            PartialEq,
            Ord,
            PartialOrd,
            serde::Serialize,
            serde::Deserialize,
            schemars::JsonSchema,
        )]
        #[serde(try_from = "String", into = "String")]
        #[cfg_attr(
            all(feature = "wire-export", not(target_arch = "wasm32")),
            derive(specta::Type)
        )]
        pub struct $name(String);

        impl TryFrom<String> for $name {
            type Error = &'static str;
            fn try_from(raw: String) -> Result<Self, Self::Error> {
                if !($valid)(&raw) {
                    return Err(concat!("invalid ", stringify!($name)));
                }
                Ok(Self(raw))
            }
        }
        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }
        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
        impl std::fmt::Debug for $name {
            fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                fmt.write_str(stringify!($name))
            }
        }
    };
}
fn identifier(value: &str) -> bool {
    Uuid::parse_str(value).is_ok_and(|id| {
        id.get_version_num() == 7 && id.get_variant() == Variant::RFC4122 && id.to_string() == value
    })
}
checked_text!(AccountProfileIdWire, identifier);
checked_text!(PrincipalSlotIdWire, identifier);
checked_text!(CeremonyIdWire, identifier);
checked_text!(ProfileLabelWire, |s: &str| !s.trim().is_empty()
    && s.chars().count() <= 128
    && !s.chars().any(char::is_control));
checked_text!(HarnessScopeKey, |s: &str| s.split_once(':').is_some_and(
    |(kind, id)| matches!(kind, "personal" | "org_commercial") && identifier(id)
));
checked_text!(SnapshotRevision, |s: &str| s
    .parse::<std::num::NonZeroU64>()
    .is_ok_and(|n| n.to_string() == s));
checked_text!(CreditBalanceWire, |s: &str| {
    let digits = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    s.split_once('.')
        .map_or_else(|| digits(s), |(a, b)| digits(a) && digits(b))
});
fn lower_hex(s: &str, length: usize) -> bool {
    s.len() == length
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
checked_text!(SkillDigestWire, |s: &str| lower_hex(s, 128));
checked_text!(MachineKeyIdWire, |s: &str| s
    .strip_prefix("mldsa65-sha512-")
    .is_some_and(|hex| lower_hex(hex, 32)));
checked_text!(DeviceUserCode, |s: &str| !s.trim().is_empty()
    && !s.chars().any(char::is_control));

// Standard padded base64, including zero unused bits. No decoding or key
// operations belong in the portable link protocol.
fn base64_bytes(s: &str, min: usize, max: usize) -> bool {
    if s.len() > max.div_ceil(3) * 4 || !s.len().is_multiple_of(4) {
        return false;
    }
    let data = s.trim_end_matches('=');
    let padding = s.len() - data.len();
    if padding > 2
        || !data
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
    {
        return false;
    }
    let Some(&last) = data.as_bytes().last() else {
        return false;
    };
    let canonical = match padding {
        2 => b"AQgw".contains(&last),
        1 => b"AEIMQUYcgkosw048".contains(&last),
        _ => true,
    };
    canonical && (min..=max).contains(&(s.len() / 4 * 3 - padding))
}
checked_text!(MlDsaPublicKey, |s: &str| base64_bytes(s, 1952, 1952));
checked_text!(MlDsaSignature, |s: &str| base64_bytes(s, 3309, 3309));
checked_text!(MlKemEncapsulationKey, |s: &str| base64_bytes(s, 1184, 1184));
checked_text!(KemCiphertext, |s: &str| base64_bytes(s, 1088, 1088));
checked_text!(HandoffNonce, |s: &str| base64_bytes(s, 12, 12));
checked_text!(AeadCiphertext, |s: &str| base64_bytes(s, 17, 65536 + 16));
