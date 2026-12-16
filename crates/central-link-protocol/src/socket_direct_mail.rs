//! Bounded direct-mail claims owned by one physical socket.

use crate::AttachmentGeneration;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use workspace_ids::MessageId;
use workspace_model::Timestamp;

/// Allow room for the typed-call ledger and authority in a hibernating attachment.
pub const SOCKET_DIRECT_MAIL_LIMIT: usize = 64;

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SocketDirectMailOffers {
    #[serde(rename = "c")]
    claimed: BTreeMap<MessageId, (Timestamp, Option<AttachmentGeneration>)>,
    #[serde(rename = "d")]
    deferred: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotOffered {
    NoLongerQueued,
    AlreadyOffered,
    Deferred,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LiveOfferOutcome {
    Offered,
    DefinitivelyNotOffered(NotOffered),
    Ambiguous,
}

impl LiveOfferOutcome {
    /// Once a physical write has begun, failure cannot prove the peer saw nothing.
    #[must_use]
    pub fn from_write(written: bool) -> Self {
        if written {
            Self::Offered
        } else {
            Self::Ambiguous
        }
    }
}

impl SocketDirectMailOffers {
    /// Past-cutoff claims (or all live claims when a durable retirement hint
    /// has arrived) are candidates for a durable retirement check. Each
    /// candidate carries its claimed attachment generation so an old hint can
    /// only release a claim that is durably absent or at a stale generation.
    pub fn retirement_candidates(
        &self,
        now: Timestamp,
        retirement_observed: bool,
    ) -> impl Iterator<Item = (&MessageId, Timestamp, Option<AttachmentGeneration>)> {
        self.claimed
            .iter()
            .filter_map(move |(message, &(cutoff, generation))| {
                (retirement_observed || cutoff <= now).then_some((message, cutoff, generation))
            })
    }

    pub fn is_claimed(&self, message: &MessageId) -> bool {
        self.claimed.contains_key(message)
    }

    pub fn has_deferred(&self) -> bool {
        self.deferred
    }

    /// Called after fallible preparation, in the same turn as the physical write.
    /// When a session returns to the same still-open socket at a higher
    /// `AttachmentGeneration` (A(g1) -> B(g2) -> A(g3)), the newer generation
    /// replaces the obsolete claim in place so the fresh offer is delivered.
    pub fn claim(
        &mut self,
        message: &MessageId,
        cutoff: Timestamp,
        generation: Option<AttachmentGeneration>,
    ) -> Result<(), NotOffered> {
        if let Some((_, existing_generation)) = self.claimed.get(message) {
            if *existing_generation == generation {
                return Err(NotOffered::AlreadyOffered);
            }
            if let (Some(existing), Some(incoming)) = (existing_generation, generation)
                && incoming <= *existing
            {
                return Err(NotOffered::AlreadyOffered);
            }
            self.claimed.insert(message.clone(), (cutoff, generation));
            return Ok(());
        }
        if self.claimed.len() >= SOCKET_DIRECT_MAIL_LIMIT {
            self.deferred = true;
            return Err(NotOffered::Deferred);
        }
        self.claimed.insert(message.clone(), (cutoff, generation));
        Ok(())
    }

    /// Release a socket claim only when the receipt's observed generation matches
    /// the currently claimed generation (including `None == None` for legacy
    /// non-session-targeted offers). A stale older-generation receipt cannot
    /// release a newer-generation claim for the same message ID.
    pub fn release_for_generation(
        &mut self,
        message: &MessageId,
        generation: Option<AttachmentGeneration>,
    ) -> bool {
        if self
            .claimed
            .get(message)
            .is_some_and(|(_, claimed_generation)| *claimed_generation == generation)
        {
            self.claimed.remove(message);
            true
        } else {
            false
        }
    }

    /// Unconditional owner-side release after Central verified durable retirement.
    pub fn release(&mut self, message: &MessageId) {
        self.claimed.remove(message);
    }

    /// The caller rescans the durable direct queue. A full scan clears the
    /// signal, and hitting the limit during that scan sets it again.
    pub fn take_deferred(&mut self) -> bool {
        if self.claimed.len() >= SOCKET_DIRECT_MAIL_LIMIT {
            return false;
        }
        std::mem::take(&mut self.deferred)
    }
}

#[cfg(test)]
#[path = "socket_direct_mail_test.rs"]
mod tests;
