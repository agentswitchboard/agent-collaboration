//! The authority values one subscriber holds: Central's ticket signing keys and every fence a
//! ticket is checked against, for the machine (Router) or the person on one machine (daemon)
//! the feed is scoped to.
//!
//! Every value is a floor that only moves forward. Applying a change older than what the table
//! holds changes nothing, so a snapshot followed by the changes after it converges on the same
//! state in whatever overlap they arrive. A key that was retired or revoked stays ended.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use central_link_protocol::ticket_authority_feed::{
    AuthorityDelta, AuthorityFloor, PublishedKeyState, PublishedTicketKey,
};
use std::collections::{BTreeMap, btree_map::Entry};
use workspace_capability_ticket::{
    KeyAlgorithm, KeyPurpose, KeyState, KeyValidationStatus, ML_DSA_65_PUBLIC_KEY_BYTES,
    TicketKeyEntry, TicketKeyId, TicketKeySetError, ValidatedTicketKeySet,
};
use workspace_ids::{PersonId, TicketSigningKeyId, WorkspaceId};

/// A Sign-in revision and whether it still admits its subject.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RevisionFloor {
    pub revision: i64,
    pub admits: bool,
}

/// A person's authority in one workspace.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MembershipFloor {
    pub workspace_auth_epoch: u64,
    pub reads_sessions: bool,
}

/// The machine's allowance into one workspace.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AllowanceFloor {
    pub allowance_generation: u64,
    pub active: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum KeyRecord {
    Usable {
        state: PublishedKeyState,
        public_key: Box<[u8; ML_DSA_65_PUBLIC_KEY_BYTES]>,
    },
    Ended,
}

/// A value the feed carried that the table cannot hold.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum AuthorityTableError {
    #[error("ticket key {kid} has no canonical 1,952-byte public key")]
    MalformedPublicKey { kid: TicketSigningKeyId },
    /// A snapshot published the same key more than once; the whole set is refused.
    #[error("the snapshot publishes ticket key {kid} more than once")]
    DuplicateKey { kid: TicketSigningKeyId },
    #[error("the published key set is invalid: {0}")]
    KeySet(#[from] TicketKeySetError),
}

/// One subscriber's applied authority.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TicketAuthorityTable {
    organization: Option<RevisionFloor>,
    persons: BTreeMap<PersonId, RevisionFloor>,
    memberships: BTreeMap<(PersonId, WorkspaceId), MembershipFloor>,
    allowances: BTreeMap<WorkspaceId, AllowanceFloor>,
    keys: BTreeMap<TicketSigningKeyId, KeyRecord>,
    key_changes: u64,
}

const fn key_rank(state: PublishedKeyState) -> u8 {
    match state {
        PublishedKeyState::Staged => 0,
        PublishedKeyState::Active => 1,
        PublishedKeyState::Grace => 2,
    }
}

fn decode_public_key(
    kid: &TicketSigningKeyId,
    text: &str,
) -> Result<Box<[u8; ML_DSA_65_PUBLIC_KEY_BYTES]>, AuthorityTableError> {
    let malformed = || AuthorityTableError::MalformedPublicKey { kid: kid.clone() };
    let bytes = URL_SAFE_NO_PAD.decode(text).map_err(|_| malformed())?;
    if text.contains('=') || URL_SAFE_NO_PAD.encode(&bytes) != text {
        return Err(malformed());
    }
    bytes.into_boxed_slice().try_into().map_err(|_| malformed())
}

/// Stores `next` under `key` unless the value there is at least as new.
fn advance<K: Ord, V: Copy>(
    map: &mut BTreeMap<K, V>,
    key: K,
    next: V,
    newer: impl Fn(&V, &V) -> bool,
) -> bool {
    match map.entry(key) {
        Entry::Vacant(vacant) => {
            vacant.insert(next);
            true
        }
        Entry::Occupied(mut occupied) if newer(&next, occupied.get()) => {
            *occupied.get_mut() = next;
            true
        }
        Entry::Occupied(_) => false,
    }
}

impl TicketAuthorityTable {
    /// Applies one floor, moving its value forward only. Returns the floor when it changed.
    pub fn apply_floor(&mut self, floor: &AuthorityFloor) -> Option<AuthorityFloor> {
        let changed = match floor {
            AuthorityFloor::Organization { revision, admits } => {
                let next = RevisionFloor {
                    revision: *revision,
                    admits: *admits,
                };
                let newer = self
                    .organization
                    .is_none_or(|current| next.revision > current.revision);
                if newer {
                    self.organization = Some(next);
                }
                newer
            }
            AuthorityFloor::Person {
                person_id,
                revision,
                admits,
            } => advance(
                &mut self.persons,
                person_id.clone(),
                RevisionFloor {
                    revision: *revision,
                    admits: *admits,
                },
                |next, current| next.revision > current.revision,
            ),
            AuthorityFloor::Membership {
                person_id,
                workspace_id,
                workspace_auth_epoch,
                reads_sessions,
            } => advance(
                &mut self.memberships,
                (person_id.clone(), workspace_id.clone()),
                MembershipFloor {
                    workspace_auth_epoch: *workspace_auth_epoch,
                    reads_sessions: *reads_sessions,
                },
                |next, current| next.workspace_auth_epoch > current.workspace_auth_epoch,
            ),
            AuthorityFloor::Allowance {
                workspace_id,
                allowance_generation,
                active,
            } => advance(
                &mut self.allowances,
                workspace_id.clone(),
                AllowanceFloor {
                    allowance_generation: *allowance_generation,
                    active: *active,
                },
                |next, current| next.allowance_generation > current.allowance_generation,
            ),
        };
        changed.then(|| floor.clone())
    }

    /// Applies a snapshot's published key set, all or nothing: every entry is decoded and checked
    /// before any is applied. A snapshot publishes each key once, so a `kid` that appears twice,
    /// or that this table already holds, refuses the whole set.
    ///
    /// # Errors
    ///
    /// A public key that is not canonical 1,952-byte base64url, or a duplicate `kid`. The table
    /// is unchanged.
    pub fn apply_published_keys(
        &mut self,
        keys: &[PublishedTicketKey],
    ) -> Result<(), AuthorityTableError> {
        let mut decoded = BTreeMap::new();
        for key in keys {
            let public_key = decode_public_key(&key.kid, &key.public_key)?;
            if self.keys.contains_key(&key.kid)
                || decoded
                    .insert(key.kid.clone(), (key.lifecycle, public_key))
                    .is_some()
            {
                return Err(AuthorityTableError::DuplicateKey {
                    kid: key.kid.clone(),
                });
            }
        }
        for (kid, (lifecycle, public_key)) in decoded {
            self.advance_key(&kid, lifecycle, Some(public_key));
        }
        Ok(())
    }

    /// Applies one change after the snapshot. Returns the floor as it now stands when a floor
    /// changed.
    ///
    /// # Errors
    ///
    /// A staged key whose public key is not canonical 1,952-byte base64url.
    pub fn apply_delta(
        &mut self,
        delta: &AuthorityDelta,
    ) -> Result<Option<AuthorityFloor>, AuthorityTableError> {
        match delta {
            AuthorityDelta::Floor { floor } => return Ok(self.apply_floor(floor)),
            AuthorityDelta::TicketKeyStaged { kid, public_key } => {
                let public_key = decode_public_key(kid, public_key)?;
                self.advance_key(kid, PublishedKeyState::Staged, Some(public_key));
            }
            AuthorityDelta::TicketKeyActivated { kid } => {
                self.advance_key(kid, PublishedKeyState::Active, None);
            }
            AuthorityDelta::TicketKeyGraced { kid } => {
                self.advance_key(kid, PublishedKeyState::Grace, None);
            }
            AuthorityDelta::TicketKeyRetired { kid } | AuthorityDelta::TicketKeyRevoked { kid } => {
                self.keys.insert(kid.clone(), KeyRecord::Ended);
                self.key_changes = self.key_changes.saturating_add(1);
            }
        }
        Ok(None)
    }

    /// Moves a key forward. A key never seen needs its public key; an ended key stays ended.
    fn advance_key(
        &mut self,
        kid: &TicketSigningKeyId,
        state: PublishedKeyState,
        public_key: Option<Box<[u8; ML_DSA_65_PUBLIC_KEY_BYTES]>>,
    ) {
        let changed = match (self.keys.get_mut(kid), public_key) {
            (Some(KeyRecord::Ended), _) => false,
            (Some(KeyRecord::Usable { state: current, .. }), _)
                if key_rank(state) <= key_rank(*current) =>
            {
                false
            }
            (Some(KeyRecord::Usable { state: current, .. }), _) => {
                *current = state;
                true
            }
            (None, Some(public_key)) => {
                self.keys
                    .insert(kid.clone(), KeyRecord::Usable { state, public_key });
                true
            }
            // A lifecycle step for a key this subscriber never saw staged carries no key to use.
            (None, None) => false,
        };
        if changed {
            self.key_changes = self.key_changes.saturating_add(1);
        }
    }

    /// The usable keys as one validated set, at this table's key-change count.
    ///
    /// # Errors
    ///
    /// Only if a stored key could not form a valid set, which the table never stores.
    pub fn key_set(&self) -> Result<ValidatedTicketKeySet, AuthorityTableError> {
        let entries = self.keys.iter().filter_map(|(kid, record)| match record {
            KeyRecord::Usable { state, public_key } => {
                let kid =
                    TicketKeyId::from_bytes(*uuid::Uuid::parse_str(kid.as_str()).ok()?.as_bytes())
                        .ok()?;
                Some(TicketKeyEntry {
                    kid,
                    algorithm: KeyAlgorithm::MlDsa65,
                    purpose: KeyPurpose::WorkspaceCapabilityTicket,
                    state: match state {
                        PublishedKeyState::Staged => KeyState::Staged,
                        PublishedKeyState::Active => KeyState::Active,
                        PublishedKeyState::Grace => KeyState::Grace,
                    },
                    public_key: public_key.to_vec(),
                    // The authenticated feed publishes only keys Central derived from their
                    // sealed seeds (Track 1 §4.4).
                    validation: KeyValidationStatus::ValidatedByUnwrapAndDerive,
                })
            }
            KeyRecord::Ended => None,
        });
        Ok(ValidatedTicketKeySet::try_new(self.key_changes, entries)?)
    }

    /// Whether `kid` is still a published key a ticket may have been signed with (staged,
    /// active or grace). A retired or revoked key, or one never seen, is not.
    #[must_use]
    pub fn publishes_key(&self, kid: &TicketSigningKeyId) -> bool {
        matches!(self.keys.get(kid), Some(KeyRecord::Usable { .. }))
    }

    /// How many key lifecycle steps the table has applied; the key set's generation.
    #[must_use]
    pub const fn key_changes(&self) -> u64 {
        self.key_changes
    }

    #[must_use]
    pub fn organization(&self) -> Option<RevisionFloor> {
        self.organization
    }

    #[must_use]
    pub fn person(&self, person_id: &PersonId) -> Option<RevisionFloor> {
        self.persons.get(person_id).copied()
    }

    #[must_use]
    pub fn persons(&self) -> &BTreeMap<PersonId, RevisionFloor> {
        &self.persons
    }

    #[must_use]
    pub fn membership(
        &self,
        person_id: &PersonId,
        workspace_id: &WorkspaceId,
    ) -> Option<MembershipFloor> {
        self.memberships
            .get(&(person_id.clone(), workspace_id.clone()))
            .copied()
    }

    #[must_use]
    pub fn allowance(&self, workspace_id: &WorkspaceId) -> Option<AllowanceFloor> {
        self.allowances.get(workspace_id).copied()
    }

    /// Every floor the table holds, for a consumer that mirrors them (the Router's release gate).
    pub fn floors(&self) -> impl Iterator<Item = AuthorityFloor> + '_ {
        let organization = self.organization.map(|floor| AuthorityFloor::Organization {
            revision: floor.revision,
            admits: floor.admits,
        });
        let persons = self
            .persons
            .iter()
            .map(|(person_id, floor)| AuthorityFloor::Person {
                person_id: person_id.clone(),
                revision: floor.revision,
                admits: floor.admits,
            });
        let memberships = self
            .memberships
            .iter()
            .map(
                |((person_id, workspace_id), floor)| AuthorityFloor::Membership {
                    person_id: person_id.clone(),
                    workspace_id: workspace_id.clone(),
                    workspace_auth_epoch: floor.workspace_auth_epoch,
                    reads_sessions: floor.reads_sessions,
                },
            );
        let allowances =
            self.allowances
                .iter()
                .map(|(workspace_id, floor)| AuthorityFloor::Allowance {
                    workspace_id: workspace_id.clone(),
                    allowance_generation: floor.allowance_generation,
                    active: floor.active,
                });
        organization
            .into_iter()
            .chain(persons)
            .chain(memberships)
            .chain(allowances)
    }
}

#[cfg(test)]
#[path = "authority_table_test.rs"]
mod tests;
