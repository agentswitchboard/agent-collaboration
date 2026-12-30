//! One subscriber's ticket authority sync session, host-independent (`sessions/DEL-23`, plan §3).
//!
//! The host registers the subscriber's live wake first, then opens the session in two steps:
//! [`TicketAuthoritySyncSession::read_snapshot`] reads the snapshot at `snapshot_seq`, and
//! [`OpeningTicketAuthoritySession::catch_up`] reads the durable high-water mark `durable_cut`,
//! sends every relevant row in `(snapshot_seq, durable_cut]` straight from the durable log, and
//! only then `RevocationSyncReady`. A change committed between the two steps is therefore in the
//! catch-up whether or not its wake has arrived. After that the host calls
//! [`TicketAuthoritySyncSession::advance`]
//! on every wake; it reads the log after the session's cursor, so a delayed or repeated wake
//! never duplicates a row and never skips one. Every value is sent as a floor, so the snapshot
//! overlapping the catch-up changes nothing at the receiver.

use super::authority_reads::{
    LoggedChange, read_durable_cut, read_logged_changes, read_machine_allowances,
    read_person_authority, read_workspace_authority,
};
use super::custody_port::TicketCustodyPort;
use super::feed_scope::{
    ScopeStep, ScopeTracker, TicketAuthorityScope, allowance_floor, membership_floor,
};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use central_link_protocol::ticket_authority_feed::{
    AuthorityDelta, AuthorityFloor, MAX_AUTHORITY_FLOORS_PER_CHUNK, PublishedKeyState,
    PublishedTicketKey, RevocationPush, RevocationSyncChunk, RevocationSyncReady,
    TicketAuthorityFeedFrame, TicketAuthorityRefusal,
};
use central_storage::StoreFailure;
use fleet_runtime_ports::CentralStore;
use fleet_signin::revocation_log::CentralRevocationEvent;
use fleet_signin::{
    authorization_floor_store::{read_organization_floor, read_person_floor},
    person_proof::{OrganizationFloorState, PersonFloorState},
    revocation_log::AllowanceAuthorityState,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use workspace_ids::{PersonId, TicketAuthoritySyncId, WorkspaceId};

use crate::ticket_key_custody::TicketKeyLifecycle;

/// Why a session could not be opened.
#[derive(Debug)]
pub enum SessionOpenFailure {
    Refused(TicketAuthorityRefusal),
    Store(StoreFailure),
}

impl From<StoreFailure> for SessionOpenFailure {
    fn from(failure: StoreFailure) -> Self {
        Self::Store(failure)
    }
}

/// A socket owns the delivery position. The unbounded scope index stays in memory.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersistedTicketFeedCursor {
    pub sync_id: TicketAuthoritySyncId,
    pub scope: TicketAuthorityScope,
    pub cursor: u64,
    pub stream_seq: u64,
}

/// An open session: its scope, its cursor into the log, and its last `stream_seq`.
pub struct TicketAuthoritySyncSession {
    sync_id: TicketAuthoritySyncId,
    tracker: ScopeTracker,
    cursor: u64,
    stream_seq: u64,
}

/// A session that has read its snapshot and not yet its catch-up.
pub struct OpeningTicketAuthoritySession {
    session: TicketAuthoritySyncSession,
    snapshot: Vec<TicketAuthorityFeedFrame>,
}

impl OpeningTicketAuthoritySession {
    /// Reads the durable cut and returns the open session with its snapshot chunks, the
    /// catch-up pushes through that cut and `Ready`, in order.
    ///
    /// # Errors
    ///
    /// A store failure is returned to the host, which answers `Unavailable`.
    pub async fn catch_up(
        self,
        host: &impl CentralStore,
        organization: &str,
    ) -> Result<(TicketAuthoritySyncSession, Vec<TicketAuthorityFeedFrame>), SessionOpenFailure>
    {
        let Self {
            mut session,
            snapshot: mut frames,
        } = self;
        let durable_cut = read_durable_cut(host).await?;
        frames.extend(
            session
                .deliver_through(host, organization, durable_cut)
                .await?,
        );
        frames.push(TicketAuthorityFeedFrame::Ready(RevocationSyncReady {
            sync_id: session.sync_id.clone(),
            last_stream_seq: session.stream_seq,
            ready_durable_seq: durable_cut,
        }));
        Ok((session, frames))
    }
}

impl TicketAuthoritySyncSession {
    #[must_use]
    pub fn persisted_cursor(&self) -> PersistedTicketFeedCursor {
        PersistedTicketFeedCursor {
            sync_id: self.sync_id.clone(),
            scope: self.tracker.scope().clone(),
            cursor: self.cursor,
            stream_seq: self.stream_seq,
        }
    }

    /// Rebuilds the scope without consuming any pending log rows. Uncertain introductions
    /// must expand again on replay. Receivers merge repeated floors monotonically.
    ///
    /// # Errors
    ///
    /// Refuses a cursor beyond the log or a failed read of the scope or log.
    pub async fn rehydrate(
        host: &impl CentralStore,
        persisted: PersistedTicketFeedCursor,
    ) -> Result<Self, StoreFailure> {
        let cut = read_durable_cut(host).await?;
        if persisted.cursor > cut {
            return Err(fleet_runtime_ports::workspace_decode_error::corrupt(
                "ticket_feed_cursor",
            ));
        }
        let pending = if persisted.cursor < cut {
            read_logged_changes(host, persisted.cursor, cut).await?
        } else {
            Vec::new()
        };
        let mut tracker = ScopeTracker::new(persisted.scope.clone());
        match persisted.scope {
            TicketAuthorityScope::Machine { machine } => {
                let current: BTreeSet<_> = read_machine_allowances(host, &machine)
                    .await?
                    .into_iter()
                    .map(|row| row.workspace_id)
                    .collect();
                let mut deferred_workspaces = BTreeSet::new();
                let mut deferred_persons = BTreeSet::new();
                for row in &pending {
                    match &row.event {
                        CentralRevocationEvent::AllowanceChanged(change)
                            if change.machine_id == machine =>
                        {
                            deferred_workspaces.insert(&change.workspace_id);
                        }
                        CentralRevocationEvent::MembershipChanged(change)
                            if current.contains(&change.workspace_id) =>
                        {
                            deferred_persons.insert(&change.person_id);
                        }
                        _ => {}
                    }
                }
                for workspace in current {
                    if !deferred_workspaces.contains(&workspace) {
                        tracker.hold_workspace(workspace.clone());
                    }
                    for member in read_workspace_authority(host, &workspace).await? {
                        if !deferred_persons.contains(&member.person_id) {
                            tracker.hold_person(member.person_id);
                        }
                    }
                }
            }
            TicketAuthorityScope::PersonOnMachine { person, .. } => {
                let deferred: BTreeSet<_> = pending
                    .iter()
                    .filter_map(|row| match &row.event {
                        CentralRevocationEvent::MembershipChanged(change)
                            if change.person_id == person =>
                        {
                            Some(&change.workspace_id)
                        }
                        _ => None,
                    })
                    .collect();
                for member in read_person_authority(host, &person).await? {
                    if !deferred.contains(&member.workspace_id) {
                        tracker.hold_workspace(member.workspace_id);
                    }
                }
            }
        }
        Ok(Self {
            sync_id: persisted.sync_id,
            tracker,
            cursor: persisted.cursor,
            stream_seq: persisted.stream_seq,
        })
    }

    /// Reads the session's snapshot at `snapshot_seq`: the published keys and every floor in
    /// scope. [`OpeningTicketAuthoritySession::catch_up`] finishes the opening.
    ///
    /// # Errors
    ///
    /// A daemon person with no readable workspace on the machine is refused; a store or
    /// custody failure is returned to the host, which answers `Unavailable`.
    pub async fn read_snapshot(
        host: &impl CentralStore,
        custody: &dyn TicketCustodyPort,
        organization: &str,
        sync_id: TicketAuthoritySyncId,
        scope: TicketAuthorityScope,
    ) -> Result<OpeningTicketAuthoritySession, SessionOpenFailure> {
        let snapshot_seq = read_durable_cut(host).await?;
        let mut session = Self {
            sync_id,
            tracker: ScopeTracker::new(scope),
            cursor: snapshot_seq,
            stream_seq: 0,
        };
        let keys = custody
            .published_keys()
            .await
            .map_err(|_| SessionOpenFailure::Refused(TicketAuthorityRefusal::Unavailable {}))?;
        let floors = session.snapshot_floors(host, organization).await?;
        let snapshot = session.chunks(snapshot_seq, published(&keys.derived_keys), floors);
        Ok(OpeningTicketAuthoritySession { session, snapshot })
    }

    /// The pushes for every relevant row committed since the last call.
    ///
    /// # Errors
    ///
    /// A store failure; the host ends the session and the subscriber resyncs.
    pub async fn advance(
        &mut self,
        host: &impl CentralStore,
        organization: &str,
    ) -> Result<Vec<TicketAuthorityFeedFrame>, StoreFailure> {
        let cut = read_durable_cut(host).await?;
        self.deliver_through(host, organization, cut).await
    }

    #[must_use]
    pub fn sync_id(&self) -> &TicketAuthoritySyncId {
        &self.sync_id
    }

    async fn snapshot_floors(
        &mut self,
        host: &impl CentralStore,
        organization: &str,
    ) -> Result<Vec<AuthorityFloor>, SessionOpenFailure> {
        let mut floors = Vec::new();
        let organization_floor = read_organization_floor(host, organization).await?.ok_or(
            SessionOpenFailure::Refused(TicketAuthorityRefusal::Unavailable {}),
        )?;
        floors.push(AuthorityFloor::Organization {
            revision: organization_floor.revision.get(),
            admits: organization_floor.state == OrganizationFloorState::Active,
        });
        let mut persons = Vec::new();
        match self.tracker.scope().clone() {
            TicketAuthorityScope::Machine { machine } => {
                for allowance in read_machine_allowances(host, &machine).await? {
                    self.tracker.hold_workspace(allowance.workspace_id.clone());
                    floors.push(allowance_floor(&allowance));
                    for member in read_workspace_authority(host, &allowance.workspace_id).await? {
                        persons.push(member.person_id.clone());
                        floors.push(membership_floor(&member));
                    }
                }
            }
            TicketAuthorityScope::PersonOnMachine { person, machine } => {
                let memberships = read_person_authority(host, &person).await?;
                let allowances = read_machine_allowances(host, &machine).await?;
                let readable = memberships.iter().any(|member| {
                    member.reads_sessions()
                        && allowances.iter().any(|allowance| {
                            allowance.workspace_id == member.workspace_id
                                && allowance.state == AllowanceAuthorityState::Active
                        })
                });
                if !readable {
                    return Err(SessionOpenFailure::Refused(
                        TicketAuthorityRefusal::NotPermitted {},
                    ));
                }
                for member in &memberships {
                    self.tracker.hold_workspace(member.workspace_id.clone());
                    floors.push(membership_floor(member));
                }
                for allowance in allowances.iter().filter(|allowance| {
                    memberships
                        .iter()
                        .any(|m| m.workspace_id == allowance.workspace_id)
                }) {
                    floors.push(allowance_floor(allowance));
                }
                persons.push(person);
            }
        }
        persons.sort();
        persons.dedup();
        for person in persons {
            if let Some(floor) = person_floor(host, organization, &person).await? {
                floors.push(floor);
            }
            self.tracker.hold_person(person);
        }
        Ok(floors)
    }

    fn chunks(
        &self,
        snapshot_seq: u64,
        keys: Vec<PublishedTicketKey>,
        floors: Vec<AuthorityFloor>,
    ) -> Vec<TicketAuthorityFeedFrame> {
        let mut pages: Vec<Vec<AuthorityFloor>> = floors
            .chunks(MAX_AUTHORITY_FLOORS_PER_CHUNK)
            .map(<[AuthorityFloor]>::to_vec)
            .collect();
        if pages.is_empty() {
            pages.push(Vec::new());
        }
        let last = pages.len() - 1;
        let mut keys = Some(keys);
        pages
            .into_iter()
            .enumerate()
            .map(|(index, floors)| {
                TicketAuthorityFeedFrame::SyncChunk(RevocationSyncChunk {
                    sync_id: self.sync_id.clone(),
                    snapshot_seq,
                    chunk_index: u32::try_from(index).unwrap_or(u32::MAX),
                    is_last_chunk: index == last,
                    ticket_keys: keys.take().unwrap_or_default(),
                    floors,
                })
            })
            .collect()
    }

    /// Projects every row in `(cursor, through]` and advances the cursor past them.
    async fn deliver_through(
        &mut self,
        host: &impl CentralStore,
        organization: &str,
        through: u64,
    ) -> Result<Vec<TicketAuthorityFeedFrame>, StoreFailure> {
        if through < self.cursor {
            return Err(fleet_runtime_ports::workspace_decode_error::corrupt(
                "ticket_feed_cursor",
            ));
        }
        if through == self.cursor {
            return Ok(Vec::new());
        }
        let rows = read_logged_changes(host, self.cursor, through).await?;
        let mut frames = Vec::new();
        for LoggedChange { seq, event } in rows {
            let mut pending = self.tracker.project(&event);
            while let Some(step) = pending.first().cloned() {
                pending.remove(0);
                match step {
                    ScopeStep::Push(delta) => frames.push(self.push(delta)),
                    ScopeStep::ExpandWorkspace(workspace) => {
                        pending.extend(self.expand_workspace(host, &workspace).await?);
                    }
                    ScopeStep::ExpandPerson(person) => {
                        if let Some(floor) = person_floor(host, organization, &person).await? {
                            frames.push(self.push(AuthorityDelta::Floor { floor }));
                        }
                    }
                }
            }
            self.cursor = seq;
        }
        self.cursor = self.cursor.max(through);
        Ok(frames)
    }

    /// What a workspace entering scope needs sent, read now. Values read now are at least as
    /// new as the row that brought the workspace in, and every later row follows.
    async fn expand_workspace(
        &mut self,
        host: &impl CentralStore,
        workspace: &WorkspaceId,
    ) -> Result<Vec<ScopeStep>, StoreFailure> {
        match self.tracker.scope().clone() {
            TicketAuthorityScope::Machine { .. } => {
                let mut steps = Vec::new();
                for member in read_workspace_authority(host, workspace).await? {
                    // A member can predate the allowance. After rehydration the tracker
                    // may know their ID even though this receiver never got their floor.
                    self.tracker.hold_person(member.person_id.clone());
                    steps.push(ScopeStep::ExpandPerson(member.person_id.clone()));
                    steps.push(ScopeStep::Push(AuthorityDelta::Floor {
                        floor: membership_floor(&member),
                    }));
                }
                Ok(steps)
            }
            TicketAuthorityScope::PersonOnMachine { machine, .. } => {
                Ok(read_machine_allowances(host, &machine)
                    .await?
                    .iter()
                    .filter(|allowance| &allowance.workspace_id == workspace)
                    .map(|allowance| {
                        ScopeStep::Push(AuthorityDelta::Floor {
                            floor: allowance_floor(allowance),
                        })
                    })
                    .collect())
            }
        }
    }

    fn push(&mut self, delta: AuthorityDelta) -> TicketAuthorityFeedFrame {
        self.stream_seq += 1;
        TicketAuthorityFeedFrame::Push(RevocationPush {
            sync_id: self.sync_id.clone(),
            stream_seq: self.stream_seq,
            delta,
        })
    }
}

async fn person_floor(
    host: &impl CentralStore,
    organization: &str,
    person: &PersonId,
) -> Result<Option<AuthorityFloor>, StoreFailure> {
    Ok(read_person_floor(host, organization, person.as_str())
        .await?
        .map(|floor| AuthorityFloor::Person {
            person_id: person.clone(),
            revision: floor.revision.get(),
            admits: floor.state == PersonFloorState::Active,
        }))
}

fn published(
    keys: &[(
        String,
        TicketKeyLifecycle,
        Box<fleet_runtime_ports::MlDsa65PublicKey>,
    )],
) -> Vec<PublishedTicketKey> {
    keys.iter()
        .filter_map(|(kid, lifecycle, public_key)| {
            let lifecycle = match lifecycle {
                TicketKeyLifecycle::Staged => PublishedKeyState::Staged,
                TicketKeyLifecycle::Active => PublishedKeyState::Active,
                TicketKeyLifecycle::Grace => PublishedKeyState::Grace,
                TicketKeyLifecycle::Retired | TicketKeyLifecycle::Revoked => return None,
            };
            Some(PublishedTicketKey {
                kid: kid.parse().ok()?,
                lifecycle,
                public_key: URL_SAFE_NO_PAD.encode(public_key.as_ref()),
            })
        })
        .collect()
}

#[cfg(test)]
#[path = "sync_session_test.rs"]
mod tests;
