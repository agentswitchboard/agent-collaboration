//! The rows Central's engine work reads and writes beyond the operation service: a delivery
//! found by the wake mail message it handed off, and a retried delivery handed off again
//! under a fresh mail message.
use super::{WakeRepository, require_one};
use crate::s4a_delivery_store_rows::{DeliveryRecord, StoredWakeDelivery};
use crate::s4a_due_entries::keep_delivery_due;
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query::query, query_as::query_as, types::Type,
};
use workspace_ids::MessageId;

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
    /// that has since been handed off again under another message is not found by the old one.
    pub(crate) async fn delivery_by_message(
        &mut self,
        message_id: &MessageId,
    ) -> Result<Option<StoredWakeDelivery>, StoreFailure> {
        read_rows!(
            StoredWakeDelivery,
            "src/queries/s4a_read_delivery_by_message.sql",
            message_id.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(|_| StoreFailure::Unavailable)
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
        keep_delivery_due(
            self.tx,
            Some(&prior.delivery),
            &next.delivery,
            next.updated_at,
        )
        .await
    }
}
