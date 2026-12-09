//! The ticket carries identifiers as 16 UUIDv7 bytes; links and stores carry them as canonical
//! text. These convert between the two without accepting anything but canonical UUIDv7.

use super::ticket_admission::FeedBinding;
use workspace_capability_ticket::{MachineId, OrganizationId, PersonId};

/// Canonical lowercase text of 16 UUID bytes.
#[must_use]
pub fn ticket_id_text(bytes: &[u8; 16]) -> Option<String> {
    Some(uuid::Uuid::from_bytes(*bytes).hyphenated().to_string())
}

/// The UUIDv7 bytes of canonical text.
#[must_use]
pub fn ticket_id_bytes(text: &str) -> Option<[u8; 16]> {
    let parsed = uuid::Uuid::parse_str(text).ok()?;
    (parsed.hyphenated().to_string() == text).then_some(*parsed.as_bytes())
}

/// A ticket's person as the feed names them.
#[must_use]
pub fn wire_person(person: PersonId) -> Option<workspace_ids::PersonId> {
    ticket_id_text(person.as_bytes())?.parse().ok()
}

/// Why a feed binding could not be formed from link identities.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("a feed identity is not a canonical UUIDv7")]
pub struct InvalidFeedIdentity;

impl FeedBinding {
    /// The Router's machine-link feed for `machine` in `organization`.
    ///
    /// # Errors
    ///
    /// An identity that is not canonical UUIDv7.
    pub fn router(
        organization: &str,
        machine: &workspace_ids::MachineId,
    ) -> Result<Self, InvalidFeedIdentity> {
        Ok(Self::RouterMachine {
            organization: id(organization, OrganizationId::from_bytes)?,
            machine: id(machine.as_str(), MachineId::from_bytes)?,
        })
    }

    /// A daemon's feed for `person` reading `target_machine` in `organization`.
    ///
    /// # Errors
    ///
    /// An identity that is not canonical UUIDv7.
    pub fn daemon(
        organization: &str,
        person: &workspace_ids::PersonId,
        target_machine: &workspace_ids::MachineId,
    ) -> Result<Self, InvalidFeedIdentity> {
        Ok(Self::DaemonPerson {
            organization: id(organization, OrganizationId::from_bytes)?,
            person: id(person.as_str(), PersonId::from_bytes)?,
            target_machine: id(target_machine.as_str(), MachineId::from_bytes)?,
        })
    }
}

fn id<T, E>(
    text: &str,
    from_bytes: fn([u8; 16]) -> Result<T, E>,
) -> Result<T, InvalidFeedIdentity> {
    from_bytes(ticket_id_bytes(text).ok_or(InvalidFeedIdentity)?).map_err(|_| InvalidFeedIdentity)
}
