#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Inbox scans and arrival-based retention.

use sqlite_storage_maintenance::TransactionStart;
use sqlx::SqliteConnection;
use std::collections::BTreeMap;
use workspace_model::central_mail::MessageRecord;

use super::{
    DeliveryHeader, DirectHandoff, HandoffState, InboxReceipt, InboxRow, InboxStore,
    InboxStoreError, ReceiptConfirmation, StoredDelivery, validate_write_timestamp,
};
use crate::StoreScan;

const INBOX_RETENTION_MILLIS: i64 = 60 * 24 * 60 * 60 * 1_000;

impl InboxStore {
    pub async fn pending_handoffs(
        &mut self,
    ) -> Result<StoreScan<Vec<MessageRecord>>, InboxStoreError> {
        Ok(self.unfinished_handoff_rows().await?.map_healthy(|rows| {
            rows.into_iter()
                .filter(|delivery| {
                    matches!(
                        delivery.state.handoff,
                        HandoffState::Pending
                            | HandoffState::Direct {
                                state: DirectHandoff::Waiting | DirectHandoff::NotKnown,
                            }
                    )
                })
                .filter_map(|delivery| delivery.message)
                .collect()
        }))
    }

    /// Every row whose handover has not completed and that still holds what it owes, in
    /// arrival order. A row whose state cannot be read is included, so its scan reports it.
    pub(super) async fn unfinished_handoff_rows(
        &mut self,
    ) -> Result<StoreScan<Vec<StoredDelivery>>, InboxStoreError> {
        let rows = select_inbox_rows!(
            "message_json",
            r#"WHERE CASE WHEN json_valid(delivery_state_json)
               THEN json_extract(delivery_state_json, '$.handoff.kind') IS NOT 'completed'
                    AND (message_json IS NOT NULL
                         OR json_extract(delivery_state_json, '$.handoff.kind') IS NOT 'notRequired')
               ELSE 1 END
             ORDER BY created_at, message_id"#,
        )
        .fetch_all(&mut self.store.connection)
        .await?;
        Ok(rows.into_iter().map(InboxRow::decode).collect())
    }

    /// Decisions still awaiting confirmation, in first-receipt order.
    pub async fn pending_receipts(
        &mut self,
    ) -> Result<StoreScan<Vec<InboxReceipt>>, InboxStoreError> {
        let rows = select_inbox_rows!(
            "message_json",
            r#"WHERE CASE WHEN json_valid(delivery_state_json)
                        THEN json_extract(delivery_state_json, '$.receipt.kind') IS NOT 'confirmed'
                        ELSE 1 END
             ORDER BY created_at, message_id"#,
        )
        .fetch_all(&mut self.store.connection)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| row.decode().map(StoredDelivery::into_receipt))
            .collect())
    }

    /// First time a receipt-confirmed row passes its arrival-based retention, in Unix milliseconds.
    pub async fn next_prune_at_ms(&mut self) -> Result<StoreScan<Option<i64>>, InboxStoreError> {
        let mut transaction = self.store.transaction(TransactionStart::Deferred).await?;
        let scan = retention_candidates(&mut transaction).await?;
        transaction.commit().await?;
        Ok(scan.map_healthy(|rows| {
            rows.into_iter()
                .filter(|delivery| {
                    !self
                        .corrupt_retention_payloads
                        .contains(&delivery.message_id)
                })
                .map(|delivery| delivery.created_at)
                .min()
                .and_then(|arrival| arrival.checked_add(INBOX_RETENTION_MILLIS))
        }))
    }

    /// Prune rows at the arrival retention boundary once Central confirms the receipt.
    pub async fn prune_past_retention(
        &mut self,
        now_ms: i64,
    ) -> Result<StoreScan<u64>, InboxStoreError> {
        validate_write_timestamp(now_ms, "now_ms")?;
        let cutoff = now_ms.saturating_sub(INBOX_RETENTION_MILLIS);
        let mut transaction = self.store.transaction(TransactionStart::Immediate).await?;
        let StoreScan {
            healthy,
            mut corrupt_rows,
        } = retention_candidates(&mut transaction).await?;
        let due: BTreeMap<_, _> = healthy
            .into_iter()
            .filter(|delivery| delivery.created_at <= cutoff)
            .map(|delivery| (delivery.message_id.to_string(), delivery.message_id))
            .collect();
        let mut removed = 0;
        if !due.is_empty() {
            // Only due, confirmed rows need a payload read before deletion.
            let candidates = select_inbox_rows!(
                "message_json",
                r#"WHERE created_at <= ? AND CASE WHEN json_valid(delivery_state_json)
                     THEN json_extract(delivery_state_json, '$.receipt.kind') = 'confirmed'
                     ELSE 0 END"#,
                cutoff,
            )
            .fetch_all(&mut *transaction)
            .await?;
            for row in candidates {
                let Some(id) = std::str::from_utf8(&row.message_id)
                    .ok()
                    .and_then(|key| due.get(key))
                else {
                    continue;
                };
                let delivery = match row.decode() {
                    Ok(delivery) => delivery,
                    Err(error) => {
                        self.corrupt_retention_payloads.insert(id.clone());
                        corrupt_rows.push(error);
                        continue;
                    }
                };
                self.corrupt_retention_payloads.remove(id);
                removed += sqlx::query!(
                    "DELETE FROM inbox_messages WHERE message_id = ?",
                    delivery.message_id.as_str()
                )
                .execute(&mut *transaction)
                .await?
                .rows_affected();
            }
        }
        transaction.commit().await?;
        Ok(StoreScan {
            healthy: removed,
            corrupt_rows,
        })
    }
}

async fn retention_candidates(
    connection: &mut SqliteConnection,
) -> Result<StoreScan<Vec<DeliveryHeader>>, InboxStoreError> {
    // Inspect the state and expiry without loading historical payload bytes.
    let rows: StoreScan<Vec<_>> = select_inbox_rows!("NULL", "")
        .fetch_all(connection)
        .await?
        .into_iter()
        .map(|row| row.decode_header())
        .collect();
    Ok(rows.map_healthy(|rows| {
        rows.into_iter()
            .filter(|delivery| {
                delivery.state.receipt == ReceiptConfirmation::Confirmed
                    && !matches!(delivery.state.handoff, HandoffState::Wake { state } if state.owes_receipt())
            })
            .collect()
    }))
}
