//! Central's durable authority feed (`central_revocation_log`, migrations 0031 and 0032).
//!
//! Every change that can invalidate a workspace-capability ticket appends one row in the same
//! transaction as the change itself: a ticket signing key's lifecycle step, a workspace
//! membership change (which also advances `workspace_auth_epoch`), a machine allowance change, and a
//! person's or the organization's Sign-in floor. The row's `seq` is the feed's order. Rows for
//! authority changes are built by `INSERT … SELECT` from the owning row just written, so the
//! logged value is exactly the committed one.
//!
//! Stored values are decoded strictly in Rust: an unknown kind, a payload that does not match its
//! kind, or a value outside its closed set is a corrupt row, never coerced.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use central_storage::{CorruptReason, GuardedStatement, SqlValue, StoreFailure};
use fleet_runtime_ports::{
    ML_DSA_65_PUBLIC_KEY_BYTES, canonical_uuid_v7,
    guarded_statements::{exact, text},
};
use serde::{Deserialize, Serialize};
use workspace_ids::{MachineId, PersonId, WorkspaceId};
use workspace_model::workspace_membership::{MembershipState, WorkspacePermission, WorkspaceRole};

/// One authority change in `central_revocation_log`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CentralRevocationEvent {
    TicketKeyStaged {
        kid: String,
        public_key_b64url: String,
    },
    TicketKeyActivated {
        kid: String,
    },
    TicketKeyGraced {
        kid: String,
    },
    TicketKeyRetired {
        kid: String,
    },
    TicketKeyRevoked {
        kid: String,
    },
    MembershipChanged(MembershipAuthorityChange),
    AllowanceChanged(AllowanceAuthorityChange),
    PersonFloorChanged(PersonFloorChange),
    OrganizationFloorChanged(OrganizationFloorChange),
}

/// A person's membership in one workspace after a change. Every change advances
/// `workspace_auth_epoch`, so a ticket issued under the earlier epoch no longer holds there.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "StoredMembershipChange", into = "StoredMembershipChange")]
pub struct MembershipAuthorityChange {
    pub workspace_id: WorkspaceId,
    pub person_id: PersonId,
    pub workspace_auth_epoch: u64,
    pub state: MembershipState,
    pub role: WorkspaceRole,
}

impl MembershipAuthorityChange {
    /// Whether the membership lets the person read the workspace's sessions (`ReadSessions`).
    #[must_use]
    pub fn reads_sessions(&self) -> bool {
        self.state == MembershipState::Active
            && self
                .role
                .permissions()
                .contains(WorkspacePermission::ReadSessions)
    }

    /// Whether the membership lets the person drive the workspace's sessions (`DriveSessions`).
    /// Every change advances the epoch, so a ticket issued before a role lost it no longer holds.
    #[must_use]
    pub fn drives_sessions(&self) -> bool {
        self.state == MembershipState::Active
            && self
                .role
                .permissions()
                .contains(WorkspacePermission::DriveSessions)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredMembershipChange {
    workspace_id: WorkspaceId,
    person_id: PersonId,
    workspace_auth_epoch: u64,
    state: String,
    role: String,
}

impl TryFrom<StoredMembershipChange> for MembershipAuthorityChange {
    type Error = String;

    fn try_from(stored: StoredMembershipChange) -> Result<Self, Self::Error> {
        Ok(Self {
            workspace_id: stored.workspace_id,
            person_id: stored.person_id,
            workspace_auth_epoch: positive(stored.workspace_auth_epoch)?,
            state: MembershipState::from_stored(&stored.state).map_err(|error| error.value)?,
            role: WorkspaceRole::from_stored(&stored.role).map_err(|error| error.value)?,
        })
    }
}

impl From<MembershipAuthorityChange> for StoredMembershipChange {
    fn from(change: MembershipAuthorityChange) -> Self {
        Self {
            workspace_id: change.workspace_id,
            person_id: change.person_id,
            workspace_auth_epoch: change.workspace_auth_epoch,
            state: change.state.as_stored().to_owned(),
            role: change.role.as_stored().to_owned(),
        }
    }
}

/// Whether a machine is allowed into a workspace.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AllowanceAuthorityState {
    Active,
    Withdrawn,
}

/// One machine's allowance into one workspace after a change. Every change advances
/// `allowance_generation`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllowanceAuthorityChange {
    pub machine_id: MachineId,
    pub workspace_id: WorkspaceId,
    pub allowance_generation: u64,
    pub state: AllowanceAuthorityState,
}

/// Whether a person's Sign-in floor still admits them.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersonFloorAuthorityState {
    Active,
    Inactive,
}

/// Whether the organization's Sign-in floor still admits anyone.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrganizationFloorAuthorityState {
    Active,
    Stopped,
    Deleted,
}

/// A person's Sign-in floor in this organization after a change.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonFloorChange {
    pub person_id: PersonId,
    pub minimum_revision: i64,
    pub state: PersonFloorAuthorityState,
}

/// The organization's Sign-in floor after a change.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrganizationFloorChange {
    pub minimum_revision: i64,
    pub state: OrganizationFloorAuthorityState,
}

fn positive(value: u64) -> Result<u64, String> {
    if value == 0 {
        Err("zero".to_owned())
    } else {
        Ok(value)
    }
}

const MEMBERSHIP_CHANGED: &str = "membership_changed";
const ALLOWANCE_CHANGED: &str = "allowance_changed";
const PERSON_FLOOR_CHANGED: &str = "person_floor_changed";
const ORGANIZATION_FLOOR_CHANGED: &str = "organization_floor_changed";

impl CentralRevocationEvent {
    #[must_use]
    pub const fn event_kind(&self) -> &'static str {
        match self {
            Self::TicketKeyStaged { .. } => "ticket_key_staged",
            Self::TicketKeyActivated { .. } => "ticket_key_activated",
            Self::TicketKeyGraced { .. } => "ticket_key_graced",
            Self::TicketKeyRetired { .. } => "ticket_key_retired",
            Self::TicketKeyRevoked { .. } => "ticket_key_revoked",
            Self::MembershipChanged(_) => MEMBERSHIP_CHANGED,
            Self::AllowanceChanged(_) => ALLOWANCE_CHANGED,
            Self::PersonFloorChanged(_) => PERSON_FLOOR_CHANGED,
            Self::OrganizationFloorChanged(_) => ORGANIZATION_FLOOR_CHANGED,
        }
    }

    /// The ticket signing key this event changes, if it is a key lifecycle event.
    #[must_use]
    pub fn ticket_key_id(&self) -> Option<&str> {
        match self {
            Self::TicketKeyStaged { kid, .. }
            | Self::TicketKeyActivated { kid }
            | Self::TicketKeyGraced { kid }
            | Self::TicketKeyRetired { kid }
            | Self::TicketKeyRevoked { kid } => Some(kid),
            Self::MembershipChanged(_)
            | Self::AllowanceChanged(_)
            | Self::PersonFloorChanged(_)
            | Self::OrganizationFloorChanged(_) => None,
        }
    }

    /// Decodes one stored row, refusing an unknown kind, a payload of another kind, or any value
    /// outside its closed set.
    ///
    /// # Errors
    ///
    /// [`StoreFailure::Corrupt`] for every refusal.
    pub fn decode_stored(event_kind: &str, payload_json: &str) -> Result<Self, StoreFailure> {
        match event_kind {
            "ticket_key_staged"
            | "ticket_key_activated"
            | "ticket_key_graced"
            | "ticket_key_retired"
            | "ticket_key_revoked"
            | MEMBERSHIP_CHANGED
            | ALLOWANCE_CHANGED
            | PERSON_FLOOR_CHANGED
            | ORGANIZATION_FLOOR_CHANGED => {}
            _ => {
                return Err(StoreFailure::Corrupt {
                    reason: CorruptReason::UnknownKind {
                        column: "event_kind".to_owned(),
                    },
                });
            }
        }
        let parsed: Self = serde_json::from_str(payload_json).map_err(|_| bad("payload_json"))?;
        if parsed.event_kind() != event_kind {
            return Err(bad("event_kind"));
        }
        if let Some(kid) = parsed.ticket_key_id()
            && (kid.len() != 36 || !canonical_uuid_v7(kid))
        {
            return Err(bad("payload_json"));
        }
        if let Self::TicketKeyStaged {
            public_key_b64url, ..
        } = &parsed
        {
            let decoded = URL_SAFE_NO_PAD
                .decode(public_key_b64url)
                .map_err(|_| bad("payload_json"))?;
            if public_key_b64url.contains('=')
                || decoded.len() != ML_DSA_65_PUBLIC_KEY_BYTES
                || URL_SAFE_NO_PAD.encode(&decoded) != *public_key_b64url
            {
                return Err(bad("payload_json"));
            }
        }
        Ok(parsed)
    }
}

fn bad(column: &str) -> StoreFailure {
    StoreFailure::Corrupt {
        reason: CorruptReason::BadValue {
            column: column.to_owned(),
        },
    }
}

/// Every append takes the next feed position inside the writing transaction, so a row's `seq`
/// orders it among committed changes.
macro_rules! append_from_owning_row {
    ($kind:literal, $payload:literal, $from:literal) => {
        concat!(
            "INSERT INTO central_revocation_log (id, seq, event_kind, payload_json, created_at, updated_at) SELECT ?1, ",
            "COALESCE((SELECT MAX(seq) FROM central_revocation_log), 0) + 1",
            ", '",
            $kind,
            "', json_object('kind', '",
            $kind,
            "', ",
            $payload,
            "), ?2, ?2 ",
            $from
        )
    };
}

const APPEND_MEMBERSHIP_SQL: &str = append_from_owning_row!(
    "membership_changed",
    "'workspace_id', workspace_id, 'person_id', person_id, 'workspace_auth_epoch', workspace_auth_epoch, 'state', state, 'role', role",
    "FROM workspace_members WHERE workspace_id = ?3 AND person_id = ?4"
);
const APPEND_ALLOWANCE_SQL: &str = append_from_owning_row!(
    "allowance_changed",
    "'machine_id', machine_id, 'workspace_id', workspace_id, 'allowance_generation', allowance_generation, 'state', state",
    "FROM login_machine_allowances WHERE machine_id = ?3 AND workspace_id = ?4"
);
const APPEND_PERSON_FLOOR_SQL: &str = append_from_owning_row!(
    "person_floor_changed",
    "'person_id', person_id, 'minimum_revision', minimum_revision, 'state', state",
    "FROM signin_person_authorization_floors WHERE organization_id = ?3 AND person_id = ?4"
);
const APPEND_ORGANIZATION_FLOOR_SQL: &str = append_from_owning_row!(
    "organization_floor_changed",
    "'minimum_revision', minimum_revision, 'state', state",
    "FROM signin_authorization_floors WHERE id = ?3"
);
const APPEND_EVENT_SQL: &str = "INSERT INTO central_revocation_log (id, seq, event_kind, payload_json, created_at, updated_at) VALUES (?, COALESCE((SELECT MAX(seq) FROM central_revocation_log), 0) + 1, ?, ?, ?, ?)";

/// Where one logged change came from, and the row identity the feed records it under.
pub struct RevocationLogAppend<'a> {
    /// The UUIDv7 primary key of the new log row.
    pub log_id: &'a str,
    /// The writing transaction's applying time, as the owning row records it.
    pub at: &'a str,
}

impl RevocationLogAppend<'_> {
    /// Logs the membership row of `person` in `workspace` as just written.
    #[must_use]
    pub fn membership(&self, workspace: &WorkspaceId, person: &PersonId) -> GuardedStatement {
        exact(
            APPEND_MEMBERSHIP_SQL,
            vec![
                text(self.log_id),
                text(self.at),
                text(workspace),
                text(person),
            ],
        )
    }

    /// Logs the allowance row of `machine` into `workspace` as just written.
    #[must_use]
    pub fn allowance(&self, machine: &str, workspace: &str) -> GuardedStatement {
        exact(
            APPEND_ALLOWANCE_SQL,
            vec![
                text(self.log_id),
                text(self.at),
                text(machine),
                text(workspace),
            ],
        )
    }

    /// Logs `person`'s Sign-in floor in `organization` as just written.
    #[must_use]
    pub fn person_floor(&self, organization: &str, person: &str) -> GuardedStatement {
        exact(
            APPEND_PERSON_FLOOR_SQL,
            vec![
                text(self.log_id),
                text(self.at),
                text(organization),
                text(person),
            ],
        )
    }

    /// Logs `organization`'s Sign-in floor as just written.
    #[must_use]
    pub fn organization_floor(&self, organization: &str) -> GuardedStatement {
        exact(
            APPEND_ORGANIZATION_FLOOR_SQL,
            vec![text(self.log_id), text(self.at), text(organization)],
        )
    }

    /// Logs a key lifecycle event, whose values the caller holds.
    ///
    /// # Errors
    ///
    /// A payload that cannot be encoded is refused as corrupt.
    pub fn ticket_key(
        &self,
        event: &CentralRevocationEvent,
    ) -> Result<GuardedStatement, StoreFailure> {
        if event.ticket_key_id().is_none() {
            return Err(bad("event_kind"));
        }
        let payload = serde_json::to_string(event).map_err(|_| bad("payload_json"))?;
        Ok(exact(
            APPEND_EVENT_SQL,
            vec![
                text(self.log_id),
                SqlValue::Text(event.event_kind().to_owned()),
                SqlValue::Text(payload),
                text(self.at),
                text(self.at),
            ],
        ))
    }
}

#[cfg(test)]
#[path = "revocation_log_test.rs"]
mod tests;
