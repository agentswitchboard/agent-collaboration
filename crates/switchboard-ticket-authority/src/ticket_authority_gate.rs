//! The applied ticket authority feed, mirrored into the read release barrier.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use central_link_protocol::ticket_authority_feed::{
    AuthorityDelta, AuthorityFloor, TicketAuthorityFeedFrame,
};
use fleet_runtime_ports::MlDsa65Verification;
use fleet_signin::ticket_authority::{
    AdmittedTicket, FeedBinding, FeedReception, TicketAdmissionRefusal, TicketAuthorityFeed,
    verify_ticket_signature,
};
use router_clock::RuntimeClock;
use switchboard_central_link::ticket_authority_lane::TicketAuthoritySink;
use switchboard_session_read_service::RevocationGate;
use workspace_ids::{TicketAuthoritySyncId, TicketSigningKeyId};

/// One subscriber's feed and the release barrier it drives. The feed's lock is held across
/// every mirror into the gate, and admission takes the same lock, so the gate never trails a
/// value admission already used.
pub struct TicketAuthorityGate {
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
            feed: Mutex::new(TicketAuthorityFeed::default()),
            gate,
            clock,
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
        let removed_key = removed_key(&frame);
        let mut feed = self.feed();
        match feed.receive(frame) {
            FeedReception::Applied {
                changed,
                became_ready,
                ..
            } => {
                if let Some(kid) = removed_key {
                    self.gate.ticket_key_removed(&kid);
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
                true
            }
            FeedReception::Stale => true,
            FeedReception::Refused(_) | FeedReception::Resync(_) => {
                self.gate.authority_lost();
                false
            }
        }
    }
}

/// The key a push retires or revokes. A key never comes back, so the gate cuts every read
/// under a ticket it signed for good, whatever phase the session is in.
fn removed_key(frame: &TicketAuthorityFeedFrame) -> Option<TicketSigningKeyId> {
    let TicketAuthorityFeedFrame::Push(push) = frame else {
        return None;
    };
    match &push.delta {
        AuthorityDelta::TicketKeyRetired { kid } | AuthorityDelta::TicketKeyRevoked { kid } => {
            Some(kid.clone())
        }
        AuthorityDelta::Floor { .. }
        | AuthorityDelta::TicketKeyStaged { .. }
        | AuthorityDelta::TicketKeyActivated { .. }
        | AuthorityDelta::TicketKeyGraced { .. } => None,
    }
}

/// One feed floor as the gate's monotone value. Every change Central commits advances the
/// floor's counter, so a value that stops admitting is cut by its advance.
fn mirror_floor(gate: &RevocationGate, floor: &AuthorityFloor) {
    match floor {
        AuthorityFloor::Organization { revision, .. } => {
            gate.advance_organization_revision(*revision);
        }
        AuthorityFloor::Person {
            person_id,
            revision,
            ..
        } => gate.advance_person_revision(person_id, *revision),
        AuthorityFloor::Membership {
            person_id,
            workspace_id,
            workspace_auth_epoch,
            ..
        } => gate.advance_workspace_auth_epoch(person_id, workspace_id, *workspace_auth_epoch),
        AuthorityFloor::Allowance {
            workspace_id,
            allowance_generation,
            ..
        } => gate.advance_allowance_generation(workspace_id, *allowance_generation),
    }
}

impl TicketAuthoritySink for TicketAuthorityGate {
    fn begin(&self, sync_id: TicketAuthoritySyncId) {
        let mut feed = self.feed();
        feed.begin(sync_id);
        self.gate.authority_lost();
    }

    fn link_lost(&self) {
        let mut feed = self.feed();
        feed.link_lost();
        self.gate.authority_lost();
    }

    fn receive(&self, frame: TicketAuthorityFeedFrame) -> bool {
        self.apply(frame)
    }
}

#[cfg(test)]
#[path = "ticket_authority_gate_test.rs"]
mod tests;
