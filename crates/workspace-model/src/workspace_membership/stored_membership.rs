//! The one interpretation of a stored `workspace_members` row (migration
//! 0028; `human-workspace-membership` M3, `data-and-access-spec` DA-R11).
//! Every reader that grants anything from a membership (governance, person
//! approvals, session create and reattachment) decodes all of the row's
//! validated values here before eligibility, so a damaged row fails loudly on
//! every path instead of authorizing through the columns a reader skipped.
use super::{MembershipAddedVia, MembershipGeneration, MembershipState, WorkspaceRole};
use crate::Timestamp;
use workspace_ids::PersonId;

/// The membership columns exactly as stored, before any is trusted.
#[derive(Clone, Copy, Debug)]
pub struct StoredMembershipColumns<'row> {
    pub role: &'row str,
    pub state: &'row str,
    /// `None` when the stored value is not an integer at all.
    pub membership_generation: Option<i64>,
    pub added_via: &'row str,
    pub removed_at: Option<&'row str>,
    pub removed_by_person_id: Option<&'row str>,
}

/// A membership row whose every value decoded and agreed with the others.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedMembership {
    pub role: WorkspaceRole,
    pub state: MembershipState,
    pub generation: MembershipGeneration,
    pub added_via: MembershipAddedVia,
    /// Present exactly when `state` is `Removed`.
    pub removed: Option<(Timestamp, PersonId)>,
}

impl ValidatedMembership {
    /// The role the row grants now, if it is active.
    #[must_use]
    pub fn active_role(&self) -> Option<WorkspaceRole> {
        (self.state == MembershipState::Active).then_some(self.role)
    }
}

/// The stored column a damaged membership row failed on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MembershipColumn {
    Role,
    State,
    MembershipGeneration,
    AddedVia,
    RemovedAt,
    RemovedByPersonId,
    /// `removed_at` / `removed_by_person_id` are not present exactly when
    /// the row is removed.
    RemovalPair,
}

impl MembershipColumn {
    /// The name a `corrupt(...)` failure reports.
    #[must_use]
    pub const fn stored_name(self) -> &'static str {
        match self {
            Self::Role => "workspace_members.role",
            Self::State => "workspace_members.state",
            Self::MembershipGeneration => "workspace_members.membership_generation",
            Self::AddedVia => "workspace_members.added_via",
            Self::RemovedAt => "workspace_members.removed_at",
            Self::RemovedByPersonId => "workspace_members.removed_by_person_id",
            Self::RemovalPair => "workspace_members.removal_pair",
        }
    }
}

impl StoredMembershipColumns<'_> {
    /// Decode every value, in a fixed order, failing on the first damaged one.
    pub fn decode(&self) -> Result<ValidatedMembership, MembershipColumn> {
        let state =
            MembershipState::from_stored(self.state).map_err(|_| MembershipColumn::State)?;
        let generation = self
            .membership_generation
            .ok_or(MembershipColumn::MembershipGeneration)
            .and_then(|stored| {
                MembershipGeneration::from_stored(stored)
                    .map_err(|_| MembershipColumn::MembershipGeneration)
            })?;
        let removed = match (state, self.removed_at, self.removed_by_person_id) {
            (MembershipState::Active, None, None) => None,
            (MembershipState::Removed, Some(at), Some(by)) => Some((
                at.parse().map_err(|_| MembershipColumn::RemovedAt)?,
                by.parse()
                    .map_err(|_| MembershipColumn::RemovedByPersonId)?,
            )),
            _ => return Err(MembershipColumn::RemovalPair),
        };
        Ok(ValidatedMembership {
            role: WorkspaceRole::from_stored(self.role).map_err(|_| MembershipColumn::Role)?,
            state,
            generation,
            added_via: MembershipAddedVia::from_stored(self.added_via)
                .map_err(|_| MembershipColumn::AddedVia)?,
            removed,
        })
    }
}

#[cfg(test)]
#[path = "stored_membership_test.rs"]
mod tests;
