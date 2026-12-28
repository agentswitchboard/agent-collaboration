//! The applied ticket authority feed, mirrored into the read release barrier.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use central_link_protocol::ticket_authority_feed::{
    AuthorityDelta, AuthorityFloor, TicketAuthorityFeedFrame,
};
use fleet_runtime_ports::MlDsa65Verification;
use fleet_signin::ticket_authority::{
    AdmittedTicket, FeedBinding, FeedReception, TicketAdmissionRefusal, TicketAuthorityFeed,
    TicketAuthorityTable, verify_ticket_signature,
};
use router_clock::RuntimeClock;
use switchboard_central_link::ticket_authority_lane::TicketAuthoritySink;
use switchboard_session_read_service::RevocationGate;
use workspace_ids::{TicketAuthoritySyncId, TicketSigningKeyId};

pub enum AuthorityChange<'a> {
    Unavailable,
    Ready {
        table: &'a TicketAuthorityTable,
        durable_seq: u64,
    },
    Push(&'a AuthorityDelta),
}

/// Runs under the feed lock. Observers must never await, perform I/O or reenter the gate.
pub trait AuthorityObserver: Send + Sync {
    fn observe(&self, change: AuthorityChange<'_>);
}

/// One subscriber's feed and the release barrier it drives. The feed's lock is held across
/// every mirror into the gate, and admission takes the same lock, so the gate never trails a
/// value admission already used.
pub struct TicketAuthorityGate {
    observer: Option<Arc<dyn AuthorityObserver>>,
    feed: Mutex<TicketAuthorityFeed>,
    gate: Arc<RevocationGate>,
    clock: Arc<dyn RuntimeClock>,
}

impl TicketAuthorityGate {
    /// A receiver with no session yet: every read under a ticket or a workspace is fenced.
    #[must_use]
    pub fn new(gate: Arc<RevocationGate>, clock: Arc<dyn RuntimeClock>) -> Self {
        gate.authority_lost();
        Self {
            observer: None,
            feed: Mutex::new(TicketAuthorityFeed::default()),
            gate,
            clock,
        }
    }

    /// Install during composition, before publishing the sink to the machine link.
    #[must_use]
    pub fn with_observer(mut self, observer: Arc<dyn AuthorityObserver>) -> Self {
        observer.observe(AuthorityChange::Unavailable);
        self.observer = Some(observer);
        self
    }

    fn fence(&self) {
        self.gate.authority_lost();
        if let Some(observer) = &self.observer {
            observer.observe(AuthorityChange::Unavailable);
        }
    }

    /// The release barrier the read service checks every reply and follow frame against.
    #[must_use]
    pub fn gate(&self) -> &Arc<RevocationGate> {
        &self.gate
    }

    /// The feed session currently ready, if any.
    #[must_use]
    pub fn ready_epoch(&self) -> Option<TicketAuthoritySyncId> {
        self.feed().ready_epoch().cloned()
    }

    fn feed(&self) -> MutexGuard<'_, TicketAuthorityFeed> {
        self.feed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Admits `token` for the authority `binding` names: decode, bind and key lookup with zero
    /// fetch against the ready feed, the ML-DSA-65 signature through `verifier`, then every
    /// fence against the feed as it stands after the signature check. The principal's fence
    /// carries this feed session, so a later session never releases it.
    ///
    /// # Errors
    ///
    /// See [`TicketAdmissionRefusal`].
    pub async fn admit(
        &self,
        binding: &FeedBinding,
        token: &[u8],
        verifier: &impl MlDsa65Verification,
    ) -> Result<AdmittedTicket, TicketAdmissionRefusal> {
        let now_ms = u64::try_from(self.clock.utc_now().timestamp_millis()).unwrap_or(0);
        let pending = self.feed().prepare_admission(binding, token, now_ms)?;
        let verified = verify_ticket_signature(pending, verifier).await?;
        self.feed().complete_admission(&verified)
    }

    /// Applies one frame and mirrors what it changed into the gate. `false` means the session
    /// cannot continue: the gate is already fenced, and the link replaces the connection unless
    /// Central refused the session.
    fn apply(&self, frame: TicketAuthorityFeedFrame) -> bool {
        let keys = match &frame {
            TicketAuthorityFeedFrame::SyncChunk(chunk) => chunk
                .ticket_keys
                .iter()
                .map(|key| KeyChange::Published(key.kid.clone()))
                .collect(),
            TicketAuthorityFeedFrame::Push(push) => match &push.delta {
                AuthorityDelta::TicketKeyStaged { kid, .. } => {
                    vec![KeyChange::Published(kid.clone())]
                }
                AuthorityDelta::TicketKeyRetired { kid } => vec![KeyChange::Retired(kid.clone())],
                AuthorityDelta::TicketKeyRevoked { kid } => vec![KeyChange::Revoked(kid.clone())],
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        enum AppliedFrame {
            Ready(u64),
            Push(AuthorityDelta),
        }
        let observed = self.observer.as_ref().and_then(|_| match &frame {
            TicketAuthorityFeedFrame::Ready(ready) => {
                Some(AppliedFrame::Ready(ready.ready_durable_seq))
            }
            TicketAuthorityFeedFrame::Push(push) => Some(AppliedFrame::Push(push.delta.clone())),
            TicketAuthorityFeedFrame::SyncChunk(_) | TicketAuthorityFeedFrame::Refused(_) => None,
        });
        let mut feed = self.feed();
        match feed.receive(frame) {
            FeedReception::Applied {
                changed,
                became_ready,
                ..
            } => {
                for key in keys {
                    match key {
                        KeyChange::Published(kid) => self.gate.ticket_key_published(kid),
                        KeyChange::Retired(kid) => self.gate.ticket_key_retired(&kid),
                        KeyChange::Revoked(kid) => self.gate.ticket_key_removed(&kid),
                    }
                }
                for floor in &changed {
                    mirror_floor(&self.gate, floor);
                }
                if became_ready {
                    if let Some(table) = feed.ready_table() {
                        for floor in table.floors() {
                            mirror_floor(&self.gate, &floor);
                        }
                    }
                    if let Some(epoch) = feed.ready_epoch() {
                        self.gate.authority_ready(epoch.clone());
                    }
                }
                if let (Some(observer), Some(change)) = (&self.observer, observed) {
                    match change {
                        AppliedFrame::Ready(durable_seq) => {
                            if let Some(table) = feed.ready_table() {
                                observer.observe(AuthorityChange::Ready { table, durable_seq });
                            }
                        }
                        AppliedFrame::Push(delta) => {
                            observer.observe(AuthorityChange::Push(&delta))
                        }
                    }
                }
                true
            }
            FeedReception::Stale => true,
            FeedReception::Refused(_) | FeedReception::Resync(_) => {
                self.fence();
                false
            }
        }
    }
}

enum KeyChange {
    Published(TicketSigningKeyId),
    Retired(TicketSigningKeyId),
    Revoked(TicketSigningKeyId),
}

fn mirror_floor(gate: &RevocationGate, floor: &AuthorityFloor) {
    match floor {
        AuthorityFloor::Organization { revision, admits } => {
            gate.record_organization(*revision, Some(*admits));
        }
        AuthorityFloor::Person {
            person_id,
            revision,
            admits,
        } => gate.record_person(person_id, *revision, Some(*admits)),
        AuthorityFloor::Membership {
            person_id,
            workspace_id,
            workspace_auth_epoch,
            reads_sessions,
        } => gate.record_membership(
            person_id,
            workspace_id,
            *workspace_auth_epoch,
            Some(*reads_sessions),
        ),
        AuthorityFloor::Allowance {
            workspace_id,
            allowance_generation,
            active,
        } => gate.record_allowance(workspace_id, *allowance_generation, Some(*active)),
    }
}

impl TicketAuthoritySink for TicketAuthorityGate {
    fn begin(&self, sync_id: TicketAuthoritySyncId) {
        let mut feed = self.feed();
        feed.begin(sync_id);
        self.fence();
    }

    fn link_lost(&self) {
        let mut feed = self.feed();
        feed.link_lost();
        self.fence();
    }

    fn receive(&self, frame: TicketAuthorityFeedFrame) -> bool {
        self.apply(frame)
    }
}

#[cfg(test)]
#[path = "ticket_authority_gate_test.rs"]
mod tests;
