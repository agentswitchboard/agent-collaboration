//! The rows Central's engine work reads and writes beyond the operation service: a delivery
//! found by the wake mail message it handed off, a retried delivery handed off again under a
//! fresh mail message, the queued offer window a delivery in flight is due at, and the repair
//! of a due entry that no longer matches its owner.
use super::{WakeRepository, read_failure, require_one};
use crate::s4a_delivery_machine::{DeliveryState, WakeDelivery};
use crate::s4a_delivery_store_rows::{DeliveryRecord, StoredWakeDelivery};
use crate::s4a_due_entries::{
    delivery_due, keep_delivery_due, keep_wake_due, s4a_delivery_due_key, s4a_wake_due_key,
};
use crate::s4a_store_values::time;
use crate::s4a_wake_model::TrackedWake;
use central_engine_model::EngineTime;
use central_storage::StoreFailure;
use fleet_engine::{DueItemKey, DueTableChange, apply_due_table_change};
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query::query, query_as::query_as, types::Type,
};
use workspace_ids::{MessageId, WakeId};
use workspace_model::automation_timing::DeliveryId;
use workspace_model::central_mail::MessageBody;

/// A wake offer whose outcome its delivery has not heard yet: still queued, or expired by
/// Central unanswered, with the window end the mail owner stored.
#[derive(Clone, Debug, sqlx::FromRow)]
pub(crate) struct StoredOfferWindow {
    pub(crate) state: String,
    pub(crate) delivery_window_ends_at: Option<String>,
}

/// The kind and body of the mail message a delivery handed off, as the mail owner stored them.
#[derive(Clone, Debug, sqlx::FromRow)]
pub(crate) struct StoredOfferBody {
    pub(crate) message_kind: String,
    pub(crate) body: String,
}

impl StoredOfferBody {
    /// The wake the offer was made for, when it is a readable wake message; anything else
    /// (another kind of message, malformed JSON, another body) names no wake.
    fn wake_id(&self) -> Option<WakeId> {
        if self.message_kind != "wake" {
            return None;
        }
        let MessageBody::Wake { wake_id, .. } = serde_json::from_str(&self.body).ok()? else {
            return None;
        };
        Some(wake_id)
    }
}

/// Where a delivery in flight stands with its wake offer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OfferWindow {
    /// The offer is still queued and its window ends at this time.
    Queued(EngineTime),
    /// Central expired the offer at this window end; the delivery has not heard yet.
    Expired(EngineTime),
}

impl OfferWindow {
    pub(crate) fn ends_at(self) -> EngineTime {
        match self {
            Self::Queued(at) | Self::Expired(at) => at,
        }
    }
}

impl<Transaction: CentralTransaction> WakeRepository<'_, Transaction>
where
    <Transaction::Database as Database>::Arguments: IntoArguments<Transaction::Database>,
    String: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    Option<String>: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    i64: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    for<'r> &'r str: ColumnIndex<<Transaction::Database as Database>::Row>,
{
    /// The delivery whose current hand-off is the wake mail message `message_id`. A delivery
    /// that has since been handed off again under another message is not found by the old one,
    /// and a message no S4a delivery handed off (a timer wake's, or any other kind) finds none.
    ///
    /// The delivery is found first, through the unique index on its message, so no read scans
    /// the delivery table and a message no S4a delivery claims is never read at all, whatever
    /// its body holds. Only a claimed message's offer is read, by its key, and its body decoded
    /// here, never in SQL: an offer that is missing, of another kind, unreadable, or made for
    /// another wake is that delivery's damage, charged to it alone, never a store failure that
    /// stops the rest.
    pub(crate) async fn delivery_by_message(
        &mut self,
        message_id: &MessageId,
    ) -> Result<Option<StoredWakeDelivery>, StoreFailure> {
        let mut deliveries = read_rows!(
            StoredWakeDelivery,
            "src/queries/s4a_read_delivery_by_message.sql",
            message_id.as_str().to_owned()
        )
        .fetch_all(self.tx.executor())
        .await
        .map_err(read_failure)?;
        if deliveries.len() > 1 {
            return Err(corrupt("automation_wake_deliveries.mail_message_id"));
        }
        let Some(delivery) = deliveries.pop() else {
            return Ok(None);
        };
        let offer = read_rows!(
            StoredOfferBody,
            "src/queries/s4a_read_offer_body.sql",
            message_id.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(read_failure)?;
        let offered_for = offer.and_then(|offer| offer.wake_id());
        if offered_for.as_ref().map(WakeId::as_str) != Some(delivery.wake_id.as_str()) {
            return Err(corrupt("mail_messages.body"));
        }
        Ok(Some(delivery))
    }

    /// Writes `next`, handed off under a new mail message, over the delivery exactly as
    /// `prior` read it.
    pub(crate) async fn redispatch_delivery(
        &mut self,
        prior: &DeliveryRecord,
        next: &DeliveryRecord,
    ) -> Result<(), StoreFailure> {
        let before = prior.columns()?;
        let columns = next.columns()?;
        let prior_due = self.delivery_due_now(&prior.delivery).await?;
        let updated = change_rows!(
            self.tx,
            "src/queries/s4a_redispatch_delivery.sql",
            columns.state,
            columns.attempt_count,
            columns.next_retry_at,
            columns.state_json,
            columns.mail_message_id,
            columns.handoff_json,
            columns.updated_at,
            columns.delivery_id,
            before.state_json,
            before.updated_at
        );
        require_one(updated)?;
        let window = self.offer_due(&next.delivery).await?;
        keep_delivery_due(
            self.tx,
            Some(prior_due),
            &next.delivery,
            window,
            next.updated_at,
        )
        .await
    }

    /// When `delivery` is due as its rows stand now: its retry, or its unheard offer's window
    /// end. Read before a write, it is the due time the delivery's attempt history belongs to.
    pub(crate) async fn delivery_due_now(
        &mut self,
        delivery: &WakeDelivery,
    ) -> Result<Option<EngineTime>, StoreFailure> {
        let window = self.offer_due(delivery).await?;
        Ok(delivery_due(delivery, window))
    }

    /// The wake offer a delivery in flight waits on, while its outcome is unheard: nothing for
    /// any other delivery, or once the Router holds or answered the offer.
    pub(crate) async fn offer_window(
        &mut self,
        delivery: &WakeDelivery,
    ) -> Result<Option<OfferWindow>, StoreFailure> {
        if !matches!(delivery.state, DeliveryState::Dispatching { .. }) {
            return Ok(None);
        }
        let column = "mail_messages.delivery_window_ends_at";
        let stored = read_rows!(
            StoredOfferWindow,
            "src/queries/s4a_read_offer_window.sql",
            delivery.handoff.message_id.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(read_failure)?;
        let Some(stored) = stored else {
            return Ok(None);
        };
        let Some(window) = stored.delivery_window_ends_at.as_deref() else {
            return Err(fleet_runtime_ports::workspace_decode_error::corrupt(column));
        };
        let ends_at = time(window, column)?;
        Ok(Some(match stored.state.as_str() {
            "queued" => OfferWindow::Queued(ends_at),
            _ => OfferWindow::Expired(ends_at),
        }))
    }

    /// The time the delivery's offer window ends, while that is what the delivery is due at.
    pub(crate) async fn offer_due(
        &mut self,
        delivery: &WakeDelivery,
    ) -> Result<Option<EngineTime>, StoreFailure> {
        Ok(self.offer_window(delivery).await?.map(OfferWindow::ends_at))
    }

    /// Re-publishes the delivery's due entry from its owner rows as they are now, after the
    /// mail owner settled its offer in this transaction or after a stale due row was found.
    pub(crate) async fn resync_delivery_due(
        &mut self,
        record: &DeliveryRecord,
        now: EngineTime,
    ) -> Result<(), StoreFailure> {
        let window = self.offer_due(&record.delivery).await?;
        keep_delivery_due(
            self.tx,
            Some(delivery_due(&record.delivery, window)),
            &record.delivery,
            window,
            now,
        )
        .await
    }

    /// Re-publishes a wake's due entry from the wake as it is now.
    pub(crate) async fn resync_wake_due(
        &mut self,
        wake: &TrackedWake,
        now: EngineTime,
    ) -> Result<(), StoreFailure> {
        keep_wake_due(self.tx, Some(wake), wake, now).await
    }

    /// Removes the due entry of a wake or delivery that no longer exists.
    pub(crate) async fn remove_wake_due(
        &mut self,
        wake_id: &WakeId,
        now: EngineTime,
    ) -> Result<(), StoreFailure> {
        self.remove_due(s4a_wake_due_key(wake_id), now).await
    }

    pub(crate) async fn remove_delivery_due(
        &mut self,
        delivery_id: &DeliveryId,
        now: EngineTime,
    ) -> Result<(), StoreFailure> {
        self.remove_due(s4a_delivery_due_key(delivery_id), now)
            .await
    }

    async fn remove_due(&mut self, key: DueItemKey, now: EngineTime) -> Result<(), StoreFailure> {
        apply_due_table_change(self.tx, &DueTableChange::RemoveItem(key), now).await
    }
}
