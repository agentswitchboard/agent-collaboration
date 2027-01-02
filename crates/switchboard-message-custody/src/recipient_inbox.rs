//! The Mac's admission of messages that central offered to a local session.

use router_clock::RuntimeClock;
use std::{collections::BTreeMap, future::Future, sync::Arc};
use switchboard_machine_core_store::{
    InboxDecision, InboxOfferExpiry, InboxRefusalReason, InboxStore, RecordDelivery,
};
use tokio::sync::{Mutex, MutexGuard};
use workspace_ids::{MachineId, MessageId, SessionRef};
use workspace_model::{
    Timestamp,
    central_mail::{MessageBody, MessageRecord},
};

use crate::{
    custody_operator::{CustodyOperatorEvent, inbox_scan},
    receipt_delivery::{ReceiptDelivery, ReceiptDeliveryError, ReceiptFrame, ReceiptFrameOutcome},
    recipient_sessions::{
        RECIPIENT_LOOKUP_BUDGET, RecipientSessionAnswer, RecipientSessionDirectory,
    },
};

pub use crate::inbox_error::InboxCustodyError;

#[path = "inbox_offer.rs"]
mod inbox_offer;
use inbox_offer::InboxOffer;

struct OfferLookup {
    directory: Arc<dyn RecipientSessionDirectory>,
    clock: Arc<dyn RuntimeClock>,
    session: SessionRef,
}

enum PriorOffer {
    Decided(InboxOfferResult),
    UpgradeSameAcceptedRecipient,
    NeedsLookup,
}

fn is_strictly_newer_generation(existing: Option<u64>, incoming: Option<u64>) -> bool {
    incoming.is_some_and(|next| existing.is_none_or(|current| next > current))
}

enum PreparedKeep<'inbox> {
    AlreadyDecided(InboxOfferResult),
    Write {
        inbox: MutexGuard<'inbox, RecipientInbox>,
        answer: RecipientSessionAnswer,
    },
}

impl OfferLookup {
    async fn resolve(self, deadline: router_clock::ClockInstant) -> RecipientSessionAnswer {
        self.directory
            .query_until(&self.session.session_id, self.clock.as_ref(), deadline)
            .await
    }
}

/// The local custody result reported after checking or recording the inbox's decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InboxOfferResult {
    Recorded { decision: InboxDecision },
    AlreadyDecided { decision: InboxDecision },
    LookupDeferred,
    DamagedRowIgnored,
}

/// Custody constructs this from the Part A inbox, the local identity and the Host's session lookup.
pub struct RecipientInbox {
    pub(super) store: InboxStore,
    machine_id: MachineId,
    directory: Arc<dyn RecipientSessionDirectory>,
    clock: Arc<dyn RuntimeClock>,
    uncommitted: BTreeMap<MessageId, InboxOffer>,
    receipts: ReceiptDelivery,
    pub(super) operator_events: Vec<CustodyOperatorEvent>,
    /// Unit tests only: how many board-notice commits succeed before the next one fails, as a
    /// store fault would. The real store has no fault seam this crate's tests may enable.
    #[cfg(test)]
    pub(crate) board_commits_before_fault: Option<usize>,
}

impl RecipientInbox {
    #[must_use]
    pub fn new(
        store: InboxStore,
        machine_id: MachineId,
        directory: Arc<dyn RecipientSessionDirectory>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            store,
            machine_id,
            directory,
            clock,
            uncommitted: BTreeMap::new(),
            receipts: ReceiptDelivery::default(),
            operator_events: Vec::new(),
            #[cfg(test)]
            board_commits_before_fault: None,
        }
    }

    /// Validate and keep an offer or its permanent refusal, retaining temporary failures for retry.
    pub async fn receive_offer(
        &mut self,
        incoming: central_link_client::ValidatedDeliveryOffer,
        arrived_at: Timestamp,
    ) -> Result<InboxOfferResult, InboxCustodyError> {
        let offer = self.start_offer(incoming, arrived_at)?;
        self.keep_or_retain(offer).await
    }

    pub(crate) fn start_offer(
        &mut self,
        incoming: central_link_client::ValidatedDeliveryOffer,
        arrived_at: Timestamp,
    ) -> Result<InboxOffer, InboxCustodyError> {
        self.start_delivery(incoming, arrived_at, None)
    }

    pub(crate) fn start_delivery(
        &mut self,
        incoming: central_link_client::ValidatedDeliveryOffer,
        arrived_at: Timestamp,
        sender: Option<workspace_model::ResolvedSender>,
    ) -> Result<InboxOffer, InboxCustodyError> {
        let (message, time_left, target_generation) = incoming.into_parts_with_generation();
        let offer = InboxOffer::from_delivery(
            *message,
            time_left,
            arrived_at,
            target_generation.map(central_link_protocol::AttachmentGeneration::get),
            sender,
        )?;
        let target = offer.target_session();
        if target.machine_id != self.machine_id {
            return Err(InboxCustodyError::WrongMachine(target.machine_id.clone()));
        }
        let chosen = match self.uncommitted.remove(offer.message_id()) {
            Some(existing)
                if !is_strictly_newer_generation(
                    existing.target_generation(),
                    offer.target_generation(),
                ) =>
            {
                existing
            }
            Some(_) | None => offer,
        };
        Ok(chosen)
    }

    /// The custody task schedules another local attempt at the next minute mark while this is true.
    #[must_use]
    pub fn needs_local_retry(&self) -> bool {
        !self.uncommitted.is_empty()
    }

    /// Report damaged inbox rows to the operator, separately from session reads.
    pub fn take_operator_events(&mut self) -> Vec<CustodyOperatorEvent> {
        std::mem::take(&mut self.operator_events)
    }

    /// Retry each offered message once, using the first arrival and payload.
    pub async fn retry_uncommitted(&mut self) -> Vec<InboxCustodyError> {
        let mut failures = Vec::new();
        for offer in self.take_uncommitted().into_values() {
            if let Err(error) = self.keep_or_retain(offer).await {
                failures.push(error);
            }
        }
        failures
    }

    pub(crate) fn take_uncommitted(&mut self) -> BTreeMap<MessageId, InboxOffer> {
        std::mem::take(&mut self.uncommitted)
    }

    pub(crate) async fn keep_shared_offer(
        inbox: &Mutex<Self>,
        offer: InboxOffer,
        stop: impl Future<Output = ()>,
    ) -> Result<InboxOfferResult, InboxCustodyError> {
        // A stopped lookup is left for Central to re-offer. After preparation
        // selects a durable write, keep it outside the cancellable wait.
        let prepared = tokio::select! {
            biased;
            () = stop => return Ok(InboxOfferResult::LookupDeferred),
            prepared = Self::prepare_shared_keep(inbox, &offer) => prepared,
        };
        let result = match prepared {
            Ok(PreparedKeep::AlreadyDecided(decided)) => Ok(decided),
            Ok(PreparedKeep::Write { mut inbox, answer }) => {
                inbox.write_offer(&offer, answer).await
            }
            Err(error) => Err(error),
        };
        inbox.lock().await.retain_on_failure(offer, &result);
        result
    }

    async fn prepare_shared_keep<'inbox>(
        inbox: &'inbox Mutex<Self>,
        offer: &InboxOffer,
    ) -> Result<PreparedKeep<'inbox>, InboxCustodyError> {
        let lookup = {
            let mut inbox = inbox.lock().await;
            match inbox.prior_decision_for_offer(offer).await? {
                PriorOffer::Decided(decided) => return Ok(PreparedKeep::AlreadyDecided(decided)),
                PriorOffer::UpgradeSameAcceptedRecipient => {
                    return Ok(PreparedKeep::Write {
                        inbox,
                        answer: RecipientSessionAnswer::KnownOnce,
                    });
                }
                PriorOffer::NeedsLookup => inbox.offer_lookup(offer),
            }
        };
        let deadline = lookup.clock.monotonic_now().after(RECIPIENT_LOOKUP_BUDGET);
        let answer = lookup.resolve(deadline).await;
        let mut inbox = inbox.lock().await;
        match inbox.prior_decision_for_offer(offer).await? {
            PriorOffer::Decided(decided) => Ok(PreparedKeep::AlreadyDecided(decided)),
            PriorOffer::UpgradeSameAcceptedRecipient => Ok(PreparedKeep::Write {
                inbox,
                answer: RecipientSessionAnswer::KnownOnce,
            }),
            PriorOffer::NeedsLookup => {
                // Close may have drained notices while the inventory lookup was
                // running. Check again under the inbox lock before a new keep,
                // using a fresh budget so an expired lookup deadline cannot abort
                // this async store read, while staying inside the worker's
                // cancellation fence.
                let answer = if answer == RecipientSessionAnswer::KnownOnce {
                    use crate::recipient_sessions::{DeliveryKind, SavedDelivery};
                    match router_clock::timeout(
                        inbox.clock.as_ref(),
                        RECIPIENT_LOOKUP_BUDGET,
                        inbox.directory.saved_delivery(
                            &offer.target_session().session_id,
                            DeliveryKind::Message,
                        ),
                    )
                    .await
                    {
                        Ok(SavedDelivery::Closed) => RecipientSessionAnswer::SessionClosed,
                        Ok(SavedDelivery::Unavailable) | Err(_) => {
                            RecipientSessionAnswer::CouldNotTell
                        }
                        Ok(SavedDelivery::Unrestricted) => answer,
                    }
                } else {
                    answer
                };
                Ok(PreparedKeep::Write { inbox, answer })
            }
        }
    }

    /// Read one session's retained messages in the order supplied by the inbox store.
    pub async fn waiting_for_session(
        &mut self,
        session: &SessionRef,
    ) -> Result<Vec<MessageRecord>, InboxCustodyError> {
        let scan = self.store.pending_handoffs().await?;
        let mut waiting = inbox_scan(scan, &mut self.operator_events);
        waiting.retain(|message| &message.target == session);
        Ok(waiting)
    }

    pub(crate) async fn pending_sender_notices(
        &mut self,
    ) -> Result<Vec<MessageRecord>, InboxCustodyError> {
        let scan = self.store.pending_handoffs().await?;
        Ok(inbox_scan(scan, &mut self.operator_events)
            .into_iter()
            .filter(|message| matches!(message.body, MessageBody::DeliveryOutcome { .. }))
            .collect())
    }

    pub(crate) async fn finish_sender_notice(
        &mut self,
        notice: &MessageId,
    ) -> Result<(), InboxCustodyError> {
        self.store
            .record_handoff(notice, self.clock.now().unix_millis())
            .await?;
        Ok(())
    }

    pub(crate) async fn next_retention_deadline(
        &mut self,
    ) -> Result<Option<i64>, InboxCustodyError> {
        let scan = self.store.next_prune_at_ms().await?;
        Ok(inbox_scan(scan, &mut self.operator_events))
    }

    pub(crate) async fn prune_past_retention(&mut self) -> Result<(), InboxCustodyError> {
        let now_ms = self.clock.now().unix_millis();
        let scan = self.store.prune_past_retention(now_ms).await?;
        inbox_scan(scan, &mut self.operator_events);
        Ok(())
    }

    /// Prepare durable decisions for the connection the driver declares ready.
    pub async fn prepare_receipts(
        &mut self,
        connection: &central_link_client::ConnectionAttempt,
    ) -> Result<Option<ReceiptFrame>, ReceiptDeliveryError> {
        let now_ms = self.clock.now().unix_millis();
        self.receipts
            .prepare_frame(
                &mut self.store,
                &mut self.operator_events,
                connection,
                now_ms,
            )
            .await
    }

    /// Observe the driver's answer to a frame prepared by this inbox.
    pub async fn settle_receipts(
        &mut self,
        submitted: ReceiptFrame,
        current_connection: Option<&central_link_client::ConnectionAttempt>,
        disposition: central_link_client::LinkLaneDisposition<
            central_link_client::CorrelatedReceiptResults,
        >,
    ) -> Result<ReceiptFrameOutcome, ReceiptDeliveryError> {
        let now_ms = self.clock.now().unix_millis();
        self.receipts
            .settle_frame(
                &mut self.store,
                &mut self.operator_events,
                submitted,
                current_connection,
                disposition,
                now_ms,
            )
            .await
    }

    async fn keep_or_retain(
        &mut self,
        offer: InboxOffer,
    ) -> Result<InboxOfferResult, InboxCustodyError> {
        let result = match self.prior_decision_for_offer(&offer).await {
            Ok(PriorOffer::Decided(decided)) => Ok(decided),
            Ok(PriorOffer::UpgradeSameAcceptedRecipient) => {
                self.write_offer(&offer, RecipientSessionAnswer::KnownOnce)
                    .await
            }
            Ok(PriorOffer::NeedsLookup) => {
                let deadline = self.clock.monotonic_now().after(RECIPIENT_LOOKUP_BUDGET);
                let answer = self.offer_lookup(&offer).resolve(deadline).await;
                self.commit_offer(&offer, answer).await
            }
            Err(error) => Err(error),
        };
        self.retain_on_failure(offer, &result);
        result
    }

    fn retain_on_failure(
        &mut self,
        offer: InboxOffer,
        result: &Result<InboxOfferResult, InboxCustodyError>,
    ) {
        if matches!(
            result,
            Ok(InboxOfferResult::LookupDeferred) | Err(InboxCustodyError::Store(_))
        ) {
            self.uncommitted.insert(offer.message_id().clone(), offer);
        }
    }

    fn offer_lookup(&self, offer: &InboxOffer) -> OfferLookup {
        OfferLookup {
            directory: self.directory.clone(),
            clock: self.clock.clone(),
            session: offer.target_session().clone(),
        }
    }

    async fn commit_offer(
        &mut self,
        offer: &InboxOffer,
        answer: RecipientSessionAnswer,
    ) -> Result<InboxOfferResult, InboxCustodyError> {
        match self.prior_decision_for_offer(offer).await? {
            PriorOffer::Decided(previous) => Ok(previous),
            PriorOffer::UpgradeSameAcceptedRecipient => {
                self.write_offer(offer, RecipientSessionAnswer::KnownOnce)
                    .await
            }
            PriorOffer::NeedsLookup => self.write_offer(offer, answer).await,
        }
    }

    async fn write_offer(
        &mut self,
        offer: &InboxOffer,
        answer: RecipientSessionAnswer,
    ) -> Result<InboxOfferResult, InboxCustodyError> {
        let message_id = offer.message_id();
        let decision = match answer {
            RecipientSessionAnswer::KnownOnce => InboxDecision::Accepted,
            RecipientSessionAnswer::SessionClosed => InboxDecision::Refused {
                reason: InboxRefusalReason::SessionClosed,
            },
            RecipientSessionAnswer::UnknownSession => InboxDecision::Refused {
                reason: InboxRefusalReason::UnknownSession,
            },
            RecipientSessionAnswer::AmbiguousSession => InboxDecision::Refused {
                reason: InboxRefusalReason::AmbiguousSession,
            },
            RecipientSessionAnswer::CouldNotTell => return Ok(InboxOfferResult::LookupDeferred),
        };
        let (message, time_left) = offer.record_to_keep();
        let arrival_ms = offer.arrived_at().timestamp_millis();
        let expiry = match time_left {
            Some(duration) => InboxOfferExpiry::DirectWithExpiry(
                arrival_ms
                    .checked_add(i64::from(u32::from(duration)))
                    .and_then(Timestamp::from_timestamp_millis)
                    .ok_or(InboxCustodyError::ExpiryOutOfRange)?,
            ),
            None => InboxOfferExpiry::SystemWithoutExpiry,
        };
        match self
            .store
            .record_delivery_with_sender(
                &message,
                decision,
                arrival_ms,
                expiry,
                offer.target_generation(),
                offer.resolved_sender(),
            )
            .await?
        {
            // The store commits the first decision or higher-generation receipt upgrade atomically.
            RecordDelivery::Inserted => Ok(InboxOfferResult::Recorded { decision }),
            RecordDelivery::Upgraded { decision } => Ok(InboxOfferResult::Recorded { decision }),
            RecordDelivery::Duplicate => self
                .prior_decision(message_id)
                .await?
                .ok_or_else(|| InboxCustodyError::MissingDecision(message_id.clone())),
        }
    }

    async fn prior_decision_for_offer(
        &mut self,
        offer: &InboxOffer,
    ) -> Result<PriorOffer, InboxCustodyError> {
        let scanned = self.store.receipt_for(offer.message_id()).await?;
        let damaged = !scanned.corrupt_rows.is_empty();
        let stored = inbox_scan(scanned, &mut self.operator_events);
        if damaged {
            return Ok(PriorOffer::Decided(InboxOfferResult::DamagedRowIgnored));
        }
        let Some(row) = stored else {
            return Ok(PriorOffer::NeedsLookup);
        };
        if !is_strictly_newer_generation(row.target_generation, offer.target_generation()) {
            return Ok(PriorOffer::Decided(InboxOfferResult::AlreadyDecided {
                decision: row.decision,
            }));
        }
        if row.decision == InboxDecision::Accepted {
            let message_scan = self.store.message_for(offer.message_id()).await?;
            let message_damaged = !message_scan.corrupt_rows.is_empty();
            let stored_message = inbox_scan(message_scan, &mut self.operator_events);
            if message_damaged {
                return Ok(PriorOffer::Decided(InboxOfferResult::DamagedRowIgnored));
            }
            if stored_message
                .as_ref()
                .is_some_and(|message| &message.target == offer.target_session())
            {
                return Ok(PriorOffer::UpgradeSameAcceptedRecipient);
            }
        }
        Ok(PriorOffer::NeedsLookup)
    }

    async fn prior_decision(
        &mut self,
        message_id: &MessageId,
    ) -> Result<Option<InboxOfferResult>, InboxCustodyError> {
        let scanned = self.store.receipt_for(message_id).await?;
        let damaged = !scanned.corrupt_rows.is_empty();
        let stored = inbox_scan(scanned, &mut self.operator_events);
        Ok(if damaged {
            Some(InboxOfferResult::DamagedRowIgnored)
        } else {
            stored.map(|row| InboxOfferResult::AlreadyDecided {
                decision: row.decision,
            })
        })
    }
}

#[path = "recipient_handoffs.rs"]
mod recipient_handoffs;

#[cfg(test)]
#[path = "recipient_inbox_test.rs"]
mod tests;
