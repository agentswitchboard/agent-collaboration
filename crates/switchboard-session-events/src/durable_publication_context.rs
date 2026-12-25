//! A batch's way from its save to its readers: offered to the inbox, then reconciled from the
//! inbox's applied state until both the owner-stamp order and the durable coverage are proven
//! (R34, R35, R47).

use std::{sync::Arc, time::Duration};

use router_clock::RuntimeClock;
use switchboard_session_log::SessionLogKey;
use uuid::Uuid;

use super::DurablePublicationOutcome;
use crate::{
    SessionLogWriter,
    owner_inbox::{
        HubPublication, HubPublicationReceipt, HubPublicationRefusal, HubPublicationStamp,
        HubSessionInbox, InboxAppliedState,
    },
    session_log_writer::SessionLogDurableCut,
};

/// How long a publisher waits for room in a full inbox, or for its session's history to stage
/// a batch against, before it reports the batch refused.
pub(super) const FULL_INBOX_WAIT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub(super) struct PublishContext {
    pub(super) save: super::PublicationSave,
    pub(super) inbox: HubSessionInbox,
    pub(super) writer: Option<Arc<SessionLogWriter>>,
    pub(super) session: SessionLogKey,
}

impl PublishContext {
    /// Offers a publication, waiting race-free for room while the inbox is full: the capacity
    /// signal is subscribed before each offer, and the exact publication is offered again.
    /// A hub without the log keeps the in-memory hub's single offer.
    pub(super) async fn offer(
        &self,
        mut publication: HubPublication,
    ) -> Result<HubPublicationReceipt, HubPublicationRefusal> {
        let Some(writer) = &self.writer else {
            return self.inbox.try_offer(publication);
        };
        let clock: &Arc<dyn RuntimeClock> = writer.clock();
        let deadline = clock.monotonic_now().after(FULL_INBOX_WAIT);
        loop {
            let mut capacity = self.inbox.capacity_returned();
            capacity.mark_unchanged();
            match self.inbox.try_offer_returning(publication) {
                Ok(receipt) => return Ok(receipt),
                Err((HubPublicationRefusal::Full, refused)) => {
                    publication = refused;
                    let waited =
                        router_clock::timeout_at(clock.as_ref(), deadline, capacity.changed())
                            .await;
                    if !matches!(waited, Ok(Ok(()))) {
                        return Err(HubPublicationRefusal::Full);
                    }
                }
                Err((refusal, _)) => return Err(refusal),
            }
        }
    }

    pub(super) async fn settle_commit(
        &self,
        stamp: HubPublicationStamp,
        durable_end: Option<(switchboard_session_log::SessionLogHistoryId, u64)>,
        offered: Result<HubPublicationReceipt, HubPublicationRefusal>,
    ) -> DurablePublicationOutcome {
        let refusal = match offered {
            Ok(receipt) => match receipt.await {
                Ok(Ok(applied)) if applied == stamp => None,
                Ok(Ok(_)) | Err(_) => Some(HubPublicationRefusal::OutOfSequence),
                Ok(Err(refusal)) => Some(refusal),
            },
            Err(refusal) => Some(refusal),
        };
        if matches!(
            refusal,
            Some(HubPublicationRefusal::Superseded | HubPublicationRefusal::Closed)
        ) {
            return DurablePublicationOutcome::Refused;
        }
        self.reconcile(stamp, durable_end).await
    }

    /// Settles a batch from the inbox's applied state: `Applied` only when the stamp order and
    /// the durable coverage both hold. A missing durable cut is installed stamp-neutrally.
    pub(super) async fn reconcile(
        &self,
        stamp: HubPublicationStamp,
        durable_end: Option<(switchboard_session_log::SessionLogHistoryId, u64)>,
    ) -> DurablePublicationOutcome {
        let InboxAppliedState::Live {
            last_applied_stamp,
            durable_coverage,
            durable_history,
        } = self.inbox.applied_state(stamp.incarnation)
        else {
            return DurablePublicationOutcome::Refused;
        };
        let durable_covered = durable_end.as_ref().is_none_or(|(history, end)| {
            durable_history.as_ref() == Some(history) && durable_coverage >= Some(*end)
        });
        let stamp_applied = last_applied_stamp >= Some(stamp.sequence);
        if durable_covered && stamp_applied {
            return DurablePublicationOutcome::Applied;
        }
        if !durable_covered {
            self.repair_durable_cut(stamp.incarnation).await;
        }
        if !stamp_applied {
            // The owner's stamp did not apply: an earlier batch is missing. The owner's own
            // rebase restores the projection; reporting this batch applied would cancel it.
            return DurablePublicationOutcome::Refused;
        }
        match self.inbox.applied_state(stamp.incarnation) {
            InboxAppliedState::Live {
                durable_coverage,
                durable_history,
                ..
            } if durable_end.as_ref().is_none_or(|(history, end)| {
                durable_history.as_ref() == Some(history) && durable_coverage >= Some(*end)
            }) =>
            {
                DurablePublicationOutcome::Applied
            }
            _ => DurablePublicationOutcome::Refused,
        }
    }

    /// Installs the committed SQLite cut the inbox is missing, without an owner stamp.
    pub(super) async fn repair_durable_cut(&self, incarnation: Uuid) {
        let Ok(Some(cut)) = self.missing_cut(incarnation).await else {
            return;
        };
        if let Ok(receipt) = self
            .offer(HubPublication::DurableCutRepair {
                incarnation,
                durable_cut: Box::new(cut),
            })
            .await
        {
            let _applied = receipt.await;
        }
    }

    /// The committed cut after what the inbox already covers in the log's current history.
    pub(super) async fn missing_cut(
        &self,
        incarnation: Uuid,
    ) -> Result<Option<SessionLogDurableCut>, ()> {
        let Some(writer) = &self.writer else {
            return Ok(None);
        };
        let Ok(head) = writer.head(&self.session).await else {
            return Err(());
        };
        let Some(head) = head else {
            return Ok(None);
        };
        let after = match self.inbox.applied_state(incarnation) {
            InboxAppliedState::Live {
                durable_coverage,
                durable_history,
                ..
            } if durable_history.as_ref() == Some(&head.history_id) => {
                durable_coverage.unwrap_or(0)
            }
            _ => 0,
        };
        writer
            .durable_cut(&self.session, after)
            .await
            .map_err(|_| ())
    }
}
