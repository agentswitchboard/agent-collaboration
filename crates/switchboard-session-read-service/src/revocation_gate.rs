//! The one release barrier every reply and follow frame passes (S14-02, D43).
//!
//! A read is admitted under the authority its principal carried: the ticket-wide organization
//! and person revisions, and each queried workspace's auth epoch and allowance generation. The
//! authority pushes newer values here as they change. A prepared reply or a queued frame is
//! made readable only while every value it was admitted under is still at least the current
//! one, checked under the gate's read lock, so an advance can never fall between the check and
//! the hand-over. Advancing a workspace's values cuts only that workspace; advancing a ticket
//! revision cuts every workspace read under that ticket. Until the ticket authority feed is
//! ready, and whenever its link is lost, every read under a ticket or a workspace is cut.

use std::collections::BTreeMap;
use std::sync::{PoisonError, RwLock};

use switchboard_session_ports::{TicketAuthorityFloors, WorkspaceFence};
use tokio::sync::watch;
use workspace_ids::{PersonId, WorkspaceId};

/// The authority one read was admitted under, for the workspaces it reads.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReleaseFence {
    pub person_id: PersonId,
    /// Absent for a local owner reading only sessions bound to no workspace.
    pub ticket_floors: Option<TicketAuthorityFloors>,
    /// Every workspace the read queried, even one that contributed nothing to the reply.
    pub workspaces: Vec<WorkspaceFence>,
}

/// The reply was not released: the authority it was admitted under was revoked.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("the read's authority was revoked before its reply was released")]
pub struct Revoked;

/// Whether the ticket authority feed is serving current values (`sessions/DEL-23`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum AuthorityFeed {
    /// No feed has synced, or the link carrying it was lost: nothing read under a ticket or a
    /// workspace is released.
    #[default]
    Unavailable,
    Ready,
}

#[derive(Default)]
struct CurrentAuthority {
    feed: AuthorityFeed,
    organization_revision: Option<i64>,
    person_revisions: BTreeMap<PersonId, i64>,
    workspace_auth_epochs: BTreeMap<(PersonId, WorkspaceId), u64>,
    allowance_generations: BTreeMap<WorkspaceId, u64>,
}

impl CurrentAuthority {
    fn holds(&self, fence: &ReleaseFence) -> bool {
        // Fail closed: a read admitted under a ticket or a workspace needs a ready feed. A
        // value the ready feed never sent is one the reader's admission already required, so
        // only an advance can cut it from here.
        let fenced = fence.ticket_floors.is_some() || !fence.workspaces.is_empty();
        if fenced && self.feed != AuthorityFeed::Ready {
            return false;
        }
        let ticket_holds = fence.ticket_floors.is_none_or(|floors| {
            self.organization_revision
                .is_none_or(|current| current <= floors.organization_revision)
                && self
                    .person_revisions
                    .get(&fence.person_id)
                    .is_none_or(|current| *current <= floors.person_revision)
        });
        ticket_holds
            && fence.workspaces.iter().all(|workspace| {
                self.workspace_auth_epochs
                    .get(&(fence.person_id.clone(), workspace.workspace_id.clone()))
                    .is_none_or(|current| *current <= workspace.workspace_auth_epoch)
                    && self
                        .allowance_generations
                        .get(&workspace.workspace_id)
                        .is_none_or(|current| *current <= workspace.allowance_generation)
            })
    }
}

/// The current authority values and the release barrier over them.
pub struct RevocationGate {
    current: RwLock<CurrentAuthority>,
    /// Counts every advance, so a waiting follow re-checks its own fence.
    advanced: watch::Sender<u64>,
    #[cfg(feature = "test-support")]
    release_hold: crate::release_hold::ReleaseHold,
    #[cfg(feature = "test-support")]
    join_hold: crate::release_hold::ReleaseHold,
}

impl Default for RevocationGate {
    fn default() -> Self {
        Self {
            current: RwLock::default(),
            advanced: watch::channel(0).0,
            #[cfg(feature = "test-support")]
            release_hold: crate::release_hold::ReleaseHold::default(),
            #[cfg(feature = "test-support")]
            join_hold: crate::release_hold::ReleaseHold::default(),
        }
    }
}

impl RevocationGate {
    /// Whether a read admitted under `fence` may still be answered.
    #[must_use]
    pub fn holds(&self, fence: &ReleaseFence) -> bool {
        self.current
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .holds(fence)
    }

    /// Hands `payload` over only while `fence` still holds.
    ///
    /// # Errors
    ///
    /// [`Revoked`] when any value the read was admitted under has advanced.
    #[cfg_attr(
        not(feature = "test-support"),
        expect(
            clippy::unused_async,
            reason = "only a test hold awaits here; callers keep one signature"
        )
    )]
    pub async fn release<Payload>(
        &self,
        fence: &ReleaseFence,
        payload: Payload,
    ) -> Result<Payload, Revoked> {
        #[cfg(feature = "test-support")]
        let _held = self.release_hold.pass().await;
        self.release_now(fence, payload)
    }

    /// Hands over `payload`, decided at this instant, only while `fence` still holds: the same
    /// check as [`Self::release`], for a reply no test holds at the barrier, such as a call's
    /// deadline ending.
    ///
    /// # Errors
    ///
    /// [`Revoked`] when any value the read was admitted under has advanced.
    pub fn release_now<Payload>(
        &self,
        fence: &ReleaseFence,
        payload: Payload,
    ) -> Result<Payload, Revoked> {
        let current = self.current.read().unwrap_or_else(PoisonError::into_inner);
        if current.holds(fence) {
            Ok(payload)
        } else {
            Err(Revoked)
        }
    }

    /// Changes whenever any value advances.
    #[must_use]
    pub fn advances(&self) -> watch::Receiver<u64> {
        self.advanced.subscribe()
    }

    /// The ticket authority feed synced: reads under tickets and workspaces may be released
    /// again, at the values it carried.
    pub fn authority_ready(&self) {
        self.advance(|current| current.feed = AuthorityFeed::Ready);
    }

    /// The feed's link was lost or it must resync: every read under a ticket or a workspace is
    /// cut until it is ready again. Values already applied stay, and only move forward.
    pub fn authority_lost(&self) {
        self.advance(|current| current.feed = AuthorityFeed::Unavailable);
    }

    /// The organization's revision moved on: every ticket issued under an older one is revoked.
    pub fn advance_organization_revision(&self, revision: i64) {
        self.advance(|current| {
            current.organization_revision = Some(
                current
                    .organization_revision
                    .map_or(revision, |old| old.max(revision)),
            );
        });
    }

    /// The person's revision moved on: every ticket of theirs issued under an older one is
    /// revoked, for every workspace it grants.
    pub fn advance_person_revision(&self, person_id: &PersonId, revision: i64) {
        self.advance(|current| {
            let entry = current
                .person_revisions
                .entry(person_id.clone())
                .or_insert(revision);
            *entry = (*entry).max(revision);
        });
    }

    /// The person's standing in one workspace moved on: only that workspace is revoked.
    pub fn advance_workspace_auth_epoch(
        &self,
        person_id: &PersonId,
        workspace_id: &WorkspaceId,
        epoch: u64,
    ) {
        self.advance(|current| {
            let entry = current
                .workspace_auth_epochs
                .entry((person_id.clone(), workspace_id.clone()))
                .or_insert(epoch);
            *entry = (*entry).max(epoch);
        });
    }

    /// This machine's allowance in one workspace moved on: only that workspace is revoked.
    pub fn advance_allowance_generation(&self, workspace_id: &WorkspaceId, generation: u64) {
        self.advance(|current| {
            let entry = current
                .allowance_generations
                .entry(workspace_id.clone())
                .or_insert(generation);
            *entry = (*entry).max(generation);
        });
    }

    fn advance(&self, change: impl FnOnce(&mut CurrentAuthority)) {
        change(&mut self.current.write().unwrap_or_else(PoisonError::into_inner));
        self.advanced
            .send_modify(|count| *count = count.wrapping_add(1));
    }

    /// Test support: holds every release until the returned guard drops, and reports how many
    /// prepared replies are waiting at the barrier.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn release_hold(&self) -> &crate::release_hold::ReleaseHold {
        &self.release_hold
    }

    /// Test support: holds every follow between its atomic join with the writer and the start
    /// of its live stream, so a test can revoke or add text inside that window.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn follow_join_hold(&self) -> &crate::release_hold::ReleaseHold {
        &self.join_hold
    }
}

#[cfg(test)]
#[path = "revocation_gate_test.rs"]
mod tests;
