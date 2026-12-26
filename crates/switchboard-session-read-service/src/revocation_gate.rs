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
//!
//! A read under a ticket is also bound to the ticket itself (`sessions/DEL-23`, F2): it is cut
//! once the key that signed the ticket is removed, once the injected clock reaches the ticket's
//! expiry, and once a different feed session is the ready one, even when that session carries
//! equal floors. Time is read only from the clock the gate was made with.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, PoisonError, RwLock};

use router_clock::RuntimeClock;
use switchboard_session_log::QueuedAuthority;
use switchboard_session_ports::{TicketFence, WorkspaceFence};
use tokio::sync::watch;
use workspace_ids::{PersonId, TicketAuthoritySyncId, TicketSigningKeyId, WorkspaceId};

/// The authority one read was admitted under, for the workspaces it reads.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReleaseFence {
    pub session: Option<Arc<SessionRelease>>,
    pub person_id: PersonId,
    /// Absent for a local owner reading only sessions bound to no workspace.
    pub ticket: Option<TicketFence>,
    /// Every workspace the read queried, even one that contributed nothing to the reply.
    pub workspaces: Vec<WorkspaceFence>,
}

/// Captured after authorization. The guarded reply checks the same log, workspace
/// and generation again, even if it waited in a transport queue.
pub struct SessionRelease {
    pub(crate) directory: Arc<dyn crate::ReadSessionDirectory>,
    pub(crate) writer: Arc<switchboard_session_events::SessionLogWriter>,
    pub(crate) id: workspace_ids::SessionId,
    pub(crate) entry: crate::SessionDirectoryEntry,
}
impl std::fmt::Debug for SessionRelease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionRelease")
            .field("entry", &self.entry)
            .finish_non_exhaustive()
    }
}
impl PartialEq for SessionRelease {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.entry.same_binding(&other.entry)
            && Arc::ptr_eq(&self.directory, &other.directory)
            && Arc::ptr_eq(&self.writer, &other.writer)
    }
}
impl Eq for SessionRelease {}

impl ReleaseFence {
    pub(crate) async fn hold_session(&self) -> Result<Option<crate::BindingLease<'_>>, Revoked> {
        let Some(session) = &self.session else {
            return Ok(None);
        };
        let lease = session
            .directory
            .hold_entry(&session.id, &session.entry)
            .await
            .ok_or(Revoked)?;
        let head = session
            .writer
            .release_check_head(&session.entry.log_key)
            .await
            .map_err(|_| Revoked)?
            .ok_or(Revoked)?;
        if head.workspace_id != session.entry.workspace_id {
            return Err(Revoked);
        }
        Ok(Some(lease))
    }
    /// When the ticket the read was admitted under expires, on the injected clock's UTC
    /// milliseconds; none for a read under no ticket.
    #[must_use]
    pub fn ticket_expires_at_ms(&self) -> Option<u64> {
        self.ticket
            .as_ref()
            .map(|ticket| ticket.binding.expires_at_ms)
    }
}

/// The reply was not released: the authority it was admitted under was revoked.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("the read's authority was revoked before its reply was released")]
pub struct Revoked;

/// Whether the ticket authority feed is serving current values (`sessions/DEL-23`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
enum AuthorityFeed {
    /// No feed has synced, or the link carrying it was lost: nothing read under a ticket or a
    /// workspace is released.
    #[default]
    Unavailable,
    /// The feed session `epoch` is ready. Only tickets admitted under it are released.
    Ready { epoch: TicketAuthoritySyncId },
}

/// R70 for an already accepted prompt. Only an incomplete view can heal on reconnect.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WaitingPermission {
    Deliver,
    Unknown { ready_count: u64 },
    Changed,
    Withdrawn,
}

impl WaitingPermission {
    // A known denial takes precedence over any gaps elsewhere in the snapshot.
    fn check_floor<T: Ord>(self, floor: Option<&Floor<T>>, accepted: T, ready_count: u64) -> Self {
        if self == Self::Withdrawn || floor.is_some_and(|f| f.permits == Some(false)) {
            Self::Withdrawn
        } else if self == Self::Changed || floor.is_some_and(|f| f.counter > accepted) {
            Self::Changed
        } else if floor.is_some_and(|f| f.counter == accepted && f.permits == Some(true)) {
            self
        } else {
            Self::Unknown { ready_count }
        }
    }
}

#[derive(Default)]
struct Floor<T> {
    counter: T,
    permits: Option<bool>,
}

impl<T: Ord> Floor<T> {
    fn record(&mut self, counter: T, permits: Option<bool>) {
        if counter > self.counter || (counter == self.counter && self.permits.is_none()) {
            *self = Self { counter, permits };
        }
    }
}

#[derive(Default)]
struct CurrentAuthority {
    feed: AuthorityFeed,
    organization_revision: Option<Floor<i64>>,
    person_revisions: BTreeMap<PersonId, Floor<i64>>,
    workspace_auth_epochs: BTreeMap<(PersonId, WorkspaceId), Floor<u64>>,
    allowance_generations: BTreeMap<WorkspaceId, Floor<u64>>,
    published_keys: BTreeSet<TicketSigningKeyId>,
    /// Ordinary retirement can become revocation while disconnected.
    retired_keys: BTreeSet<TicketSigningKeyId>,
    /// Emergency revocations observed in this run are final across reconnects.
    revoked_keys: BTreeSet<TicketSigningKeyId>,
    ready_count: u64,
    /// Signing keys retired or revoked. A key never comes back, so this only grows.
    removed_keys: BTreeSet<TicketSigningKeyId>,
}

impl CurrentAuthority {
    fn waiting_permission(&self, authority: &QueuedAuthority) -> WaitingPermission {
        let unknown = WaitingPermission::Unknown {
            ready_count: self.ready_count,
        };
        let Some(ticket) = &authority.ticket else {
            return if authority.workspaces.is_empty() {
                WaitingPermission::Deliver
            } else {
                WaitingPermission::Withdrawn
            };
        };
        if self.feed == AuthorityFeed::Unavailable {
            return unknown;
        }
        let kid = &ticket.signing_key_id;
        if self.revoked_keys.contains(kid) {
            return WaitingPermission::Withdrawn;
        }
        let mut result = if self.retired_keys.contains(kid) || self.published_keys.contains(kid) {
            WaitingPermission::Deliver
        } else {
            unknown
        };
        result = result
            .check_floor(
                self.organization_revision.as_ref(),
                ticket.organization_revision,
                self.ready_count,
            )
            .check_floor(
                self.person_revisions.get(&authority.person_id),
                ticket.person_revision,
                self.ready_count,
            );
        for workspace in &authority.workspaces {
            let key = (authority.person_id.clone(), workspace.workspace_id.clone());
            result = result
                .check_floor(
                    self.workspace_auth_epochs.get(&key),
                    workspace.workspace_auth_epoch,
                    self.ready_count,
                )
                .check_floor(
                    self.allowance_generations.get(&workspace.workspace_id),
                    workspace.allowance_generation,
                    self.ready_count,
                );
        }
        result
    }

    fn holds(&self, fence: &ReleaseFence, now_ms: u64) -> bool {
        // Fail closed: a read admitted under a ticket or a workspace needs a ready feed. A
        // value the ready feed never sent is one the reader's admission already required, so
        // only an advance can cut it from here.
        let fenced = fence.ticket.is_some() || !fence.workspaces.is_empty();
        let ready_epoch = match &self.feed {
            AuthorityFeed::Ready { epoch } => Some(epoch),
            AuthorityFeed::Unavailable => None,
        };
        if fenced && ready_epoch.is_none() {
            return false;
        }
        let ticket_holds = fence.ticket.as_ref().is_none_or(|ticket| {
            let (floors, binding) = (ticket.floors, &ticket.binding);
            ready_epoch == Some(&binding.feed_epoch)
                && now_ms < binding.expires_at_ms
                && !self.removed_keys.contains(&binding.kid)
                && self
                    .organization_revision
                    .as_ref()
                    .is_none_or(|current| current.counter <= floors.organization_revision)
                && self
                    .person_revisions
                    .get(&fence.person_id)
                    .is_none_or(|current| current.counter <= floors.person_revision)
        });
        ticket_holds
            && fence.workspaces.iter().all(|workspace| {
                self.workspace_auth_epochs
                    .get(&(fence.person_id.clone(), workspace.workspace_id.clone()))
                    .is_none_or(|current| current.counter <= workspace.workspace_auth_epoch)
                    && self
                        .allowance_generations
                        .get(&workspace.workspace_id)
                        .is_none_or(|current| current.counter <= workspace.allowance_generation)
            })
    }
}

/// The current authority values and the release barrier over them.
pub struct RevocationGate {
    current: RwLock<CurrentAuthority>,
    /// The one injected clock a ticket's expiry is read against.
    clock: Arc<dyn RuntimeClock>,
    /// Counts every advance, so a waiting follow re-checks its own fence.
    advanced: watch::Sender<u64>,
    ready: watch::Sender<()>,
    #[cfg(feature = "test-support")]
    release_hold: crate::release_hold::ReleaseHold,
    #[cfg(feature = "test-support")]
    join_hold: crate::release_hold::ReleaseHold,
    #[cfg(feature = "test-support")]
    capture_hold: crate::release_hold::ReleaseHold,
}

impl RevocationGate {
    /// A gate whose feed has not synced yet, reading ticket expiry from `clock`.
    #[must_use]
    pub fn new(clock: Arc<dyn RuntimeClock>) -> Self {
        Self {
            current: RwLock::default(),
            clock,
            advanced: watch::channel(0).0,
            ready: watch::channel(()).0,
            #[cfg(feature = "test-support")]
            release_hold: crate::release_hold::ReleaseHold::default(),
            #[cfg(feature = "test-support")]
            join_hold: crate::release_hold::ReleaseHold::default(),
            #[cfg(feature = "test-support")]
            capture_hold: crate::release_hold::ReleaseHold::default(),
        }
    }

    /// The injected clock's UTC milliseconds; a time before 1970 counts as zero.
    fn now_ms(&self) -> u64 {
        u64::try_from(self.clock.utc_now().timestamp_millis()).unwrap_or(0)
    }

    /// Whether the ticket authority feed is synced now. While it is not, nothing under a
    /// ticket or a workspace holds: a queued prompt then pauses rather than being refused,
    /// since Central could not be asked (R70).
    #[must_use]
    pub fn authority_is_ready(&self) -> bool {
        matches!(
            self.current
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .feed,
            AuthorityFeed::Ready { .. }
        )
    }

    /// The current feed session, if ready.
    #[must_use]
    pub fn ready_epoch(&self) -> Option<TicketAuthoritySyncId> {
        match &self
            .current
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .feed
        {
            AuthorityFeed::Ready { epoch } => Some(epoch.clone()),
            AuthorityFeed::Unavailable => None,
        }
    }

    /// Whether a read admitted under `fence` may still be answered.
    #[must_use]
    pub fn holds(&self, fence: &ReleaseFence) -> bool {
        let now_ms = self.now_ms();
        self.current
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .holds(fence, now_ms)
    }

    /// Hands `payload` over only while `fence` still holds.
    ///
    /// # Errors
    ///
    /// [`Revoked`] when any value the read was admitted under has advanced.
    pub async fn release<Payload>(
        &self,
        fence: &ReleaseFence,
        payload: Payload,
    ) -> Result<Payload, Revoked> {
        #[cfg(feature = "test-support")]
        let _held = self.release_hold.pass().await;
        self.release_unheld(fence, payload).await
    }

    pub(crate) async fn release_unheld<Payload>(
        &self,
        fence: &ReleaseFence,
        payload: Payload,
    ) -> Result<Payload, Revoked> {
        // An already revoked ticket must not wait for the directory or log.
        // The final check below still runs under the release lock.
        if !self.holds(fence) {
            return Err(Revoked);
        }
        let _lease = fence.hold_session().await?;
        self.release_checked(fence, || payload)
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
        self.try_release_into(fence, || payload)
    }

    /// Runs `deliver` only while `fence` still holds, under the gate's read lock: every
    /// advance takes the write lock, so none can fall between the check and the hand-over
    /// `deliver` makes (`mac-cutover/DEL-15`). `deliver` must not wait.
    ///
    /// # Errors
    ///
    /// [`Revoked`] when any value the read was admitted under has advanced; `deliver` then
    /// never runs.
    pub fn try_release_into<Delivered>(
        &self,
        fence: &ReleaseFence,
        deliver: impl FnOnce() -> Delivered,
    ) -> Result<Delivered, Revoked> {
        // A synchronous caller cannot re-open the durable binding.
        if fence.session.is_some() {
            return Err(Revoked);
        }
        self.release_checked(fence, deliver)
    }

    fn release_checked<T>(
        &self,
        fence: &ReleaseFence,
        deliver: impl FnOnce() -> T,
    ) -> Result<T, Revoked> {
        let now_ms = self.now_ms();
        let current = self.current.read().unwrap_or_else(PoisonError::into_inner);
        if current.holds(fence, now_ms) {
            Ok(deliver())
        } else {
            Err(Revoked)
        }
    }

    /// [`Self::try_release_into`] after the test hold every release passes, so a test can
    /// revoke between a reply's preparation and its hand-over.
    ///
    /// # Errors
    ///
    /// [`Revoked`] when any value the read was admitted under has advanced.
    pub async fn hand_over<Delivered>(
        &self,
        fence: &ReleaseFence,
        deliver: impl FnOnce() -> Delivered,
    ) -> Result<Delivered, Revoked> {
        #[cfg(feature = "test-support")]
        let _held = self.release_hold.pass().await;
        // An already revoked ticket must not wait for the directory or log.
        // The final check below still runs under the release lock.
        if !self.holds(fence) {
            return Err(Revoked);
        }
        let _lease = fence.hold_session().await?;
        self.release_checked(fence, deliver)
    }

    /// Test support: whether an advance would have to wait now, because a release holds the
    /// gate's read lock.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn advance_would_wait(&self) -> bool {
        matches!(
            self.current.try_write(),
            Err(std::sync::TryLockError::WouldBlock)
        )
    }

    /// When, on the injected clock's elapsed time, the ticket `fence` was admitted under
    /// expires, so an idle follow wakes and re-checks at that moment; none for a read under no
    /// ticket.
    #[must_use]
    pub fn ticket_expiry_deadline(
        &self,
        fence: &ReleaseFence,
    ) -> Option<router_clock::ClockInstant> {
        let expires_at_ms = fence.ticket_expires_at_ms()?;
        // Sample elapsed time first. An advance between samples may wake us
        // early (we recheck), but must never extend the ticket lifetime.
        let now = self.clock.monotonic_now();
        let remaining = expires_at_ms.saturating_sub(self.now_ms());
        Some(now.after(std::time::Duration::from_millis(remaining)))
    }

    /// Changes whenever any value advances.
    #[must_use]
    pub fn advances(&self) -> watch::Receiver<u64> {
        self.advanced.subscribe()
    }

    /// The ticket authority feed session `epoch` synced: reads under tickets admitted in that
    /// session, and reads under workspaces, may be released again at the values it carried. A
    /// read admitted under an earlier session stays cut; its reader is admitted again.
    pub fn authority_ready(&self, epoch: TicketAuthoritySyncId) {
        self.advance(|current| {
            current.feed = AuthorityFeed::Ready { epoch };
            current.ready_count = current.ready_count.wrapping_add(1);
        });
        self.ready.send_replace(());
    }

    /// A ready snapshot wakes queues waiting for a complete view of their sender.
    #[must_use]
    pub fn ready_changes(&self) -> watch::Receiver<()> {
        self.ready.subscribe()
    }

    /// A wake for an earlier snapshot must not release a newly parked queue.
    #[must_use]
    pub fn ready_since(&self, ready_count: u64) -> bool {
        let current = self.current.read().unwrap_or_else(PoisonError::into_inner);
        current.ready_count != ready_count && matches!(current.feed, AuthorityFeed::Ready { .. })
    }

    /// Recheck the original grant independently of ticket lifetime and feed session.
    #[must_use]
    pub fn waiting_permission(&self, authority: &QueuedAuthority) -> WaitingPermission {
        self.current
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .waiting_permission(authority)
    }

    pub fn ticket_key_published(&self, kid: TicketSigningKeyId) {
        self.advance(|current| {
            current.published_keys.insert(kid);
        });
    }

    /// Ordinary retirement cuts live tickets but preserves accepted work. A
    /// revocation always wins, including one seen before a replayed retirement.
    pub fn ticket_key_retired(&self, kid: &TicketSigningKeyId) {
        self.advance(|current| {
            current.removed_keys.insert(kid.clone());
            if !current.revoked_keys.contains(kid) {
                current.retired_keys.insert(kid.clone());
            }
        });
    }

    /// A ticket signing key was emergency-revoked: every read under a ticket it
    /// signed is cut, at once and for good.
    pub fn ticket_key_removed(&self, kid: &TicketSigningKeyId) {
        self.advance(|current| {
            current.removed_keys.insert(kid.clone());
            current.revoked_keys.insert(kid.clone());
            current.retired_keys.remove(kid);
        });
    }

    /// The feed's link was lost or it must resync: every read under a ticket or a workspace is
    /// cut until it is ready again. Counter maxima and emergency revocations survive.
    pub fn authority_lost(&self) {
        self.advance(|current| {
            current.feed = AuthorityFeed::Unavailable;
            current.published_keys.clear();
            current.retired_keys.clear();
            // Retain the high water marks for live fences, but require fresh
            // evidence for each permission in the next snapshot.
            if let Some(floor) = &mut current.organization_revision {
                floor.permits = None;
            }
            for floor in current.person_revisions.values_mut() {
                floor.permits = None;
            }
            for floor in current.workspace_auth_epochs.values_mut() {
                floor.permits = None;
            }
            for floor in current.allowance_generations.values_mut() {
                floor.permits = None;
            }
        });
    }

    pub fn advance_organization_revision(&self, revision: i64) {
        self.record_organization(revision, None);
    }

    pub fn record_organization(&self, revision: i64, admits: Option<bool>) {
        self.advance(|current| {
            current
                .organization_revision
                .get_or_insert(Floor {
                    counter: revision,
                    permits: admits,
                })
                .record(revision, admits)
        });
    }

    pub fn advance_person_revision(&self, person_id: &PersonId, revision: i64) {
        self.record_person(person_id, revision, None);
    }

    pub fn record_person(&self, person_id: &PersonId, revision: i64, admits: Option<bool>) {
        self.advance(|current| {
            current
                .person_revisions
                .entry(person_id.clone())
                .or_insert(Floor {
                    counter: revision,
                    permits: admits,
                })
                .record(revision, admits)
        });
    }

    pub fn advance_workspace_auth_epoch(
        &self,
        person_id: &PersonId,
        workspace_id: &WorkspaceId,
        epoch: u64,
    ) {
        self.record_membership(person_id, workspace_id, epoch, None);
    }

    pub fn record_membership(
        &self,
        person_id: &PersonId,
        workspace_id: &WorkspaceId,
        epoch: u64,
        reads_sessions: Option<bool>,
    ) {
        self.advance(|current| {
            current
                .workspace_auth_epochs
                .entry((person_id.clone(), workspace_id.clone()))
                .or_default()
                .record(epoch, reads_sessions)
        });
    }

    pub fn advance_allowance_generation(&self, workspace_id: &WorkspaceId, generation: u64) {
        self.record_allowance(workspace_id, generation, None);
    }

    pub fn record_allowance(
        &self,
        workspace_id: &WorkspaceId,
        generation: u64,
        active: Option<bool>,
    ) {
        self.advance(|current| {
            current
                .allowance_generations
                .entry(workspace_id.clone())
                .or_default()
                .record(generation, active)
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

    /// Test support: hold a fresh read after admission but before it captures the log.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn capture_hold(&self) -> &crate::release_hold::ReleaseHold {
        &self.capture_hold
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
