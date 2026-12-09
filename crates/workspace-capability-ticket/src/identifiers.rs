//! Validated 16-byte UUIDv7 identifiers and workspace permission bitmasks for
//! workspace-capability tickets (Track 1 §1.1–§1.2).

use std::fmt;
use std::str::FromStr;
use uuid::{Uuid, Variant};

/// A 16-byte value or text string failed the RFC 4122 UUIDv7 validation check.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum InvalidUuidV7 {
    #[error("{field} is not canonical lowercase RFC UUIDv7 text")]
    MalformedText { field: &'static str },
    #[error("{field} UUID version must be 7")]
    WrongVersion { field: &'static str },
    #[error("{field} UUID variant must be RFC 4122")]
    WrongVariant { field: &'static str },
    #[error("{field} must use canonical lowercase hyphenated UUIDv7 text")]
    NonCanonicalText { field: &'static str },
}

fn validate_uuid_v7_bytes(field: &'static str, bytes: [u8; 16]) -> Result<[u8; 16], InvalidUuidV7> {
    let parsed = Uuid::from_bytes(bytes);
    if parsed.get_version_num() != 7 {
        return Err(InvalidUuidV7::WrongVersion { field });
    }
    if parsed.get_variant() != Variant::RFC4122 {
        return Err(InvalidUuidV7::WrongVariant { field });
    }
    Ok(bytes)
}

fn parse_uuid_v7_str(field: &'static str, value: &str) -> Result<[u8; 16], InvalidUuidV7> {
    let parsed = Uuid::parse_str(value).map_err(|_| InvalidUuidV7::MalformedText { field })?;
    if parsed.get_version_num() != 7 {
        return Err(InvalidUuidV7::WrongVersion { field });
    }
    if parsed.get_variant() != Variant::RFC4122 {
        return Err(InvalidUuidV7::WrongVariant { field });
    }
    if parsed.hyphenated().to_string() != value {
        return Err(InvalidUuidV7::NonCanonicalText { field });
    }
    Ok(*parsed.as_bytes())
}

macro_rules! ticket_uuid_v7 {
    ($($(#[$doc:meta])* $name:ident),+ $(,)?) => {
        $(
            $(#[$doc])*
            #[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Hash)]
            pub struct $name([u8; 16]);

            impl $name {
                /// Validates that `bytes` encode an RFC 4122 UUIDv7.
                pub fn from_bytes(bytes: [u8; 16]) -> Result<Self, InvalidUuidV7> {
                    validate_uuid_v7_bytes(stringify!($name), bytes).map(Self)
                }

                /// The 16-byte big-endian UUIDv7 wire representation.
                #[must_use]
                pub const fn as_bytes(&self) -> &[u8; 16] {
                    &self.0
                }
            }

            impl FromStr for $name {
                type Err = InvalidUuidV7;

                fn from_str(value: &str) -> Result<Self, Self::Err> {
                    parse_uuid_v7_str(stringify!($name), value).map(Self)
                }
            }

            impl fmt::Display for $name {
                fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                    write!(formatter, "{}", Uuid::from_bytes(self.0).hyphenated())
                }
            }

            impl fmt::Debug for $name {
                fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                    write!(formatter, "{}({})", stringify!($name), self)
                }
            }
        )+
    };
}

ticket_uuid_v7!(
    /// Identifier of a Central ticket-signing key (`kid`).
    TicketKeyId,
    /// Correlation identifier of one workspace-capability ticket.
    TicketId,
    /// Owning organization identifier.
    OrganizationId,
    /// Person identifier authorized by the ticket.
    PersonId,
    /// Target machine identifier bound to the ticket.
    MachineId,
    /// Granted workspace identifier.
    WorkspaceId,
);

/// Workspace permission byte outside the valid non-zero `{0x01, 0x02, 0x03}` mask.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("workspace permissions byte 0x{raw:02x} must be non-zero with only bits 0x01 and 0x02")]
pub struct InvalidPermissions {
    pub raw: u8,
}

/// Validated non-zero workspace grant permissions (`permissions & !0x03 == 0 && permissions != 0`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
#[repr(u8)]
pub enum WorkspacePermissions {
    Read = 0x01,
    Write = 0x02,
    ReadWrite = 0x03,
}

impl WorkspacePermissions {
    /// Parses a wire permission byte, rejecting zero and any unknown high bits.
    pub const fn from_byte(raw: u8) -> Result<Self, InvalidPermissions> {
        match raw {
            0x01 => Ok(Self::Read),
            0x02 => Ok(Self::Write),
            0x03 => Ok(Self::ReadWrite),
            _ => Err(InvalidPermissions { raw }),
        }
    }

    #[must_use]
    pub const fn as_byte(self) -> u8 {
        self as u8
    }

    #[must_use]
    pub const fn allows_read(self) -> bool {
        matches!(self, Self::Read | Self::ReadWrite)
    }

    #[must_use]
    pub const fn allows_write(self) -> bool {
        matches!(self, Self::Write | Self::ReadWrite)
    }
}

#[cfg(test)]
#[path = "identifiers_test.rs"]
mod tests;
