#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Inbox scans and arrival-based retention.

use sqlite_storage_maintenance::TransactionStart;
use sqlx::SqliteConnection;
use std::collections::BTreeMap;
use workspace_model::central_mail::MessageRecord;

use super::{
    DeliveryHeader, DirectHandoff, HandoffState, InboxReceipt, InboxReceiptRow, InboxRow,
    InboxStore, InboxStoreError, ReceiptConfirmation, StoredDelivery, validate_write_timestamp,
};
use crate::StoreScan;
use workspace_ids::MessageId;

const INBOX_RETENTION_MILLIS: i64 = 60 * 24 * 60 * 60 * 1_000;

// Keep these predicates aligned with the partial indexes. The plan tests explain
// these same checked queries, including their projection and ordering.
macro_rules! indexed_inbox_rows {
    (board_notice_handoffs) => {
        select_inbox_rows!("message_json",r#"WHERE (CASE WHEN json_valid(delivery_state_json) THEN
    CASE json_extract(delivery_state_json, '$.handoff.kind')
        WHEN 'pending' THEN CASE WHEN json_valid(message_json)
            THEN COALESCE(json_extract(message_json, '$.body.kind') = 'notice', 1)
            ELSE 1 END
        WHEN 'boardNotice' THEN CASE WHEN json_valid(message_json) THEN
            json_extract(delivery_state_json, '$.family') IS NOT 'system'
            OR json_extract(delivery_state_json, '$.decision.kind') IS NOT 'accepted'
            OR json_extract(message_json, '$.body.kind') IS NOT 'notice'
            OR COALESCE(json_array_length(message_json, '$.body.items'), 0) = 0
            OR COALESCE(json_extract(delivery_state_json, '$.handoff.state.kind')
                NOT IN ('notKnown', 'expired'), 1)
            ELSE 1 END
        WHEN 'completed' THEN 0 WHEN 'notRequired' THEN 0
        WHEN 'direct' THEN 0 WHEN 'wake' THEN 0
        ELSE 1 END
    ELSE 1 END) = 1
            ORDER BY created_at, message_id"#,)
    };
    (board_notice_headers, $through:expr) => {
        sqlx::query!(
            r#"SELECT CAST(message_id AS BLOB) AS "message_id!: Vec<u8>", created_at, updated_at,
              CAST(expires_at AS INTEGER) AS "expires_at?: i64",
              CAST(NULL AS BLOB) AS "message_json?: Vec<u8>",
              CAST(delivery_state_json AS BLOB) AS "delivery_state_json!: Vec<u8>",
              (typeof(message_id) = 'text') AS "key_is_text!: bool",
              CASE WHEN typeof(created_at) <> 'integer' THEN 1
                   WHEN typeof(updated_at) <> 'integer' THEN 2
                   WHEN typeof(expires_at) NOT IN ('integer','null') THEN 3
                   ELSE 0 END AS "integer_fault!: i64",
              CASE WHEN json_valid(message_json) THEN json_extract(message_json, '$.target.machineId') END AS "machine?: String",
              CASE WHEN json_valid(message_json) THEN json_extract(message_json, '$.target.sessionId') END AS "session?: String",
              CASE WHEN json_valid(message_json) THEN
        json_extract(message_json, '$.body.kind') = 'notice'
        AND json_extract(message_json, '$.messageId') = message_id
        AND json_array_length(message_json, '$.body.items') > 0
    ELSE 0 END AS "valid_notice?: bool"
            FROM inbox_messages INDEXED BY inbox_messages_board_notice_handoffs
            WHERE (CASE WHEN json_valid(delivery_state_json) THEN
    CASE json_extract(delivery_state_json, '$.handoff.kind')
        WHEN 'pending' THEN CASE WHEN json_valid(message_json)
            THEN COALESCE(json_extract(message_json, '$.body.kind') = 'notice', 1)
            ELSE 1 END
        WHEN 'boardNotice' THEN CASE WHEN json_valid(message_json) THEN
            json_extract(delivery_state_json, '$.family') IS NOT 'system'
            OR json_extract(delivery_state_json, '$.decision.kind') IS NOT 'accepted'
            OR json_extract(message_json, '$.body.kind') IS NOT 'notice'
            OR COALESCE(json_array_length(message_json, '$.body.items'), 0) = 0
            OR COALESCE(json_extract(delivery_state_json, '$.handoff.state.kind')
                NOT IN ('notKnown', 'expired'), 1)
            ELSE 1 END
        WHEN 'completed' THEN 0 WHEN 'notRequired' THEN 0
        WHEN 'direct' THEN 0 WHEN 'wake' THEN 0
        ELSE 1 END
    ELSE 1 END) = 1 AND created_at <= ? ORDER BY created_at, message_id"#, $through
        )
    };
    (board_notice_ids,$ids:expr) => {
        select_inbox_rows!("message_json","WHERE message_id IN (SELECT value FROM json_each(?))",$ids,)
    };
    (pending_handoffs) => {
        select_inbox_rows!(
            "message_json",
            r#"WHERE (CASE WHEN json_valid(delivery_state_json) THEN
                   COALESCE(
                       json_extract(delivery_state_json, '$.handoff.kind')
                           NOT IN ('completed', 'notRequired', 'direct', 'boardNotice', 'wake'),
                       1
                   )
                   OR (
                       json_extract(delivery_state_json, '$.handoff.kind') = 'direct'
                       AND COALESCE(
                           json_extract(delivery_state_json, '$.handoff.state.kind')
                               NOT IN ('writing', 'notSeen', 'noticeRefused', 'seen'),
                           1
                       )
                   )
                   OR (
                       message_json IS NOT NULL
                       AND json_extract(delivery_state_json, '$.handoff.kind') = 'notRequired'
                   )
               ELSE 1 END) = 1
               ORDER BY created_at, message_id"#,
        )
    };
    (all_wake_handoffs) => {
        select_inbox_rows!(
            "message_json",
            r#"WHERE (CASE WHEN json_valid(delivery_state_json) THEN
                   json_extract(delivery_state_json, '$.handoff.kind') = 'wake'
                   OR (
                       json_extract(delivery_state_json, '$.handoff.kind') = 'pending'
                       AND CASE WHEN json_valid(message_json)
                           THEN COALESCE(json_extract(message_json, '$.body.kind') = 'wake', 1)
                           ELSE 1 END
                   )
               ELSE 1 END) = 1
               ORDER BY created_at, message_id"#,
        )
    };
    (wake_handoffs) => {
        select_inbox_rows!(
            "message_json",
            r#"WHERE (CASE WHEN json_valid(delivery_state_json) THEN
                   json_extract(delivery_state_json, '$.handoff.kind') = 'wake'
                   OR (
                       json_extract(delivery_state_json, '$.handoff.kind') = 'pending'
                       AND CASE WHEN json_valid(message_json)
                           THEN COALESCE(json_extract(message_json, '$.body.kind') = 'wake', 1)
                           ELSE 1 END
                   )
               ELSE 1 END) = 1
               AND CASE WHEN json_valid(delivery_state_json) THEN
                   json_extract(delivery_state_json, '$.handoff.kind') IS NOT 'wake'
                   OR COALESCE(json_extract(delivery_state_json, '$.handoff.state.kind')
                       NOT IN ('seen', 'refused', 'notKnown'), 1)
               ELSE 1 END
               ORDER BY created_at, message_id"#,
        )
    };
    (waiting_direct_by_recipient, $target:expr) => {
        select_inbox_rows!(
            "message_json",
            r#"WHERE json_valid(message_json) = 1
                 AND (CASE WHEN json_valid(delivery_state_json) THEN
                      json_extract(delivery_state_json, '$.family') = 'direct'
                      AND (json_extract(delivery_state_json, '$.handoff.kind') = 'pending'
                           OR (json_extract(delivery_state_json, '$.handoff.kind') = 'direct'
                               AND json_extract(delivery_state_json, '$.handoff.state.kind') = 'waiting'))
                      ELSE 0 END) = 1
                 AND json_extract(message_json, '$.target.machineId') = ?
                 AND json_extract(message_json, '$.target.sessionId') = ?
               ORDER BY created_at, message_id"#,
            $target.machine_id.as_str(), $target.session_id.as_str(),
        )
    };
    (waiting_direct_notices) => {
        select_inbox_rows!(
            "message_json",
            r#"WHERE (CASE WHEN json_valid(delivery_state_json) THEN
                   json_extract(delivery_state_json, '$.family') IS NOT 'system'
                   AND CASE WHEN json_extract(delivery_state_json, '$.handoff.kind') = 'direct' THEN
                       COALESCE(
                           json_extract(delivery_state_json, '$.handoff.state.kind')
                               NOT IN ('writing', 'notKnown', 'notSeen', 'noticeRefused', 'seen'),
                           1
                       )
                   ELSE COALESCE(
                           json_extract(delivery_state_json, '$.handoff.kind')
                               NOT IN ('completed', 'notRequired'),
                           1
                       ) END
               ELSE 1 END) = 1
               AND (CASE WHEN json_valid(message_json) THEN
                   json_extract(message_json, '$.body.delivery') IS NOT 'queue'
                   AND json_extract(message_json, '$.body.delivery') IS NOT 'steer'
               ELSE 1 END) = 1
               ORDER BY created_at, message_id"#,
        )
    };
    (pending_receipts) => {
        select_inbox_rows!(
            "message_json",
            r#"WHERE (CASE WHEN json_valid(delivery_state_json)
                   THEN json_extract(delivery_state_json, '$.receipt.kind') IS NOT 'confirmed'
                   ELSE 1 END) = 1
               ORDER BY created_at, message_id"#,
        )
    };
    (owed_handoff_receipts) => {
        select_inbox_rows!(
            "message_json",
            r#"WHERE json_valid(delivery_state_json) = 1
                 AND json_extract(delivery_state_json, '$.handoff.state.receipt.kind') = 'owed'
               ORDER BY created_at, message_id"#,
        )
    };
    (receipt_answer, $ids:expr) => {
        select_inbox_rows!(
            "message_json",
            "WHERE message_id IN (SELECT value FROM json_each(?))",
            $ids,
        )
    };
    (direct_recovery) => {
        select_inbox_rows!(
            "message_json",
            r#"WHERE (message_json IS NOT NULL AND NOT json_valid(message_json))
                  OR CASE WHEN json_valid(delivery_state_json) THEN
                     CASE json_extract(delivery_state_json, '$.handoff.kind')
                         WHEN 'direct' THEN COALESCE(
                             json_extract(delivery_state_json, '$.handoff.state.kind')
                                 NOT IN ('waiting', 'notKnown', 'notSeen', 'noticeRefused', 'seen'), 1)
                         WHEN 'wake' THEN COALESCE(
                             json_extract(delivery_state_json, '$.handoff.state.kind')
                                 NOT IN ('waiting', 'writing', 'notKnown', 'refused', 'seen'), 1)
                         WHEN 'boardNotice' THEN COALESCE(
                             json_extract(delivery_state_json, '$.handoff.state.kind')
                                 NOT IN ('writing', 'notKnown', 'expired'), 1)
                         WHEN 'pending' THEN 0
                         WHEN 'completed' THEN 0
                         WHEN 'notRequired' THEN 0
                         ELSE 1 END
                     ELSE 1 END"#,
        )
    };
    (any_owed_handoff_receipts) => {
        sqlx::query_scalar::<sqlx::Sqlite, bool>(
            "SELECT EXISTS(SELECT 1 FROM inbox_messages
             WHERE json_valid(delivery_state_json) = 1
               AND json_extract(delivery_state_json, '$.handoff.state.receipt.kind') = 'owed')"
        )
    };
    (readable_direct_inbox, $target:expr, $limit:expr, $offset:expr) => {
        select_inbox_rows!(
            "message_json",
            r#"WHERE json_valid(delivery_state_json) = 1
                 AND json_valid(message_json) = 1
                 AND json_extract(delivery_state_json, '$.decision.kind') = 'accepted'
                 AND json_extract(message_json, '$.body.kind') IN ('direct', 'wake')
                 AND COALESCE(
                     json_extract(delivery_state_json, '$.handoff.kind') = 'direct'
                     AND json_extract(delivery_state_json, '$.handoff.state.kind') = 'noticeRefused',
                     0
                 ) = 0
                 AND COALESCE(
                     json_extract(delivery_state_json, '$.handoff.kind') = 'wake'
                     AND json_extract(delivery_state_json, '$.handoff.state.kind') = 'refused',
                     0
                 ) = 0
                 AND json_extract(message_json, '$.target.machineId') = ?
                 AND json_extract(message_json, '$.target.sessionId') = ?
               ORDER BY created_at DESC, message_id DESC LIMIT ? OFFSET ?"#,
            $target.machine_id.as_str(), $target.session_id.as_str(), $limit, $offset,
        )
    };
    (malformed_json) => {
        select_inbox_rows!(
            "message_json",
            r#"WHERE json_valid(delivery_state_json) = 0
                  OR (message_json IS NOT NULL AND json_valid(message_json) = 0)
               ORDER BY created_at, message_id"#,
        )
    };
}
pub(super) use indexed_inbox_rows;

impl StoredDelivery {
    fn into_receipt_row(self) -> InboxReceiptRow {
        let decision = InboxReceiptRow::Decision {
            message_id: self.message_id.clone(),
            target_generation: self.state.target_generation,
            delivery_receipt_confirmed: self.state.receipt == ReceiptConfirmation::Confirmed,
        };
        if self.state.family == super::InboxOfferFamily::Direct {
            self.into_direct_handoff()
                .map_or(decision, InboxReceiptRow::Direct)
        } else {
            self.into_wake_handoff()
                .map_or(decision, InboxReceiptRow::Wake)
        }
    }
}

fn receipt_rows(rows: Vec<InboxRow>) -> StoreScan<Vec<InboxReceiptRow>> {
    rows.into_iter()
        .map(|row| row.decode().map(StoredDelivery::into_receipt_row))
        .collect()
}

impl InboxStore {
    #[cfg(feature = "test-support")]
    pub(crate) async fn test_connection(&mut self) -> Result<&mut SqliteConnection, sqlx::Error> {
        self.store.connection_mut().await
    }

    /// Final receipt candidates in arrival order across both handover kinds.
    pub async fn owed_handoff_receipts(
        &mut self,
    ) -> Result<StoreScan<Vec<InboxReceiptRow>>, InboxStoreError> {
        let rows = indexed_inbox_rows!(owed_handoff_receipts)
            .fetch_all(self.store.connection_mut().await?)
            .await?;
        Ok(receipt_rows(rows))
    }

    /// A frame can name a direct message twice. Read each stored row just once.
    pub async fn receipt_answer_rows(
        &mut self,
        ids: &[&MessageId],
    ) -> Result<StoreScan<Vec<InboxReceiptRow>>, InboxStoreError> {
        let ids = serde_json::to_string(ids)?;
        let rows = indexed_inbox_rows!(receipt_answer, ids)
            .fetch_all(self.store.connection_mut().await?)
            .await?;
        Ok(receipt_rows(rows))
    }

    /// Once per start, walk the table. No existing index covers writing and
    /// damaged rows together, and adding one would prevent rollback.
    pub async fn scan_writing_direct_handoffs(
        &mut self,
    ) -> Result<StoreScan<Vec<super::DirectHandoffRow>>, InboxStoreError> {
        let rows = indexed_inbox_rows!(direct_recovery)
            .fetch_all(self.store.connection_mut().await?)
            .await?;
        let scan: StoreScan<Vec<_>> = rows.into_iter().map(InboxRow::decode).collect();
        Ok(scan.map_healthy(|rows| {
            rows.into_iter()
                .filter_map(StoredDelivery::into_direct_handoff)
                .filter(|row| {
                    matches!(
                        row.handoff,
                        DirectHandoff::Writing { .. } | DirectHandoff::PendingPickup { .. }
                    )
                })
                .collect()
        }))
    }

    pub(super) async fn all_wake_rows(
        &mut self,
    ) -> Result<StoreScan<Vec<StoredDelivery>>, InboxStoreError> {
        let rows = indexed_inbox_rows!(all_wake_handoffs)
            .fetch_all(self.store.connection_mut().await?)
            .await?;
        Ok(rows.into_iter().map(InboxRow::decode).collect())
    }

    pub async fn pending_handoffs(
        &mut self,
    ) -> Result<StoreScan<Vec<MessageRecord>>, InboxStoreError> {
        let rows = indexed_inbox_rows!(pending_handoffs)
            .fetch_all(self.store.connection_mut().await?)
            .await?;
        let scan: StoreScan<Vec<_>> = rows.into_iter().map(InboxRow::decode).collect();
        Ok(scan.map_healthy(|rows| {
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

    /// Unfinished wake candidates in arrival order, including rows with unreadable state.
    pub(super) async fn unfinished_handoff_rows(
        &mut self,
    ) -> Result<StoreScan<Vec<StoredDelivery>>, InboxStoreError> {
        let rows = indexed_inbox_rows!(wake_handoffs)
            .fetch_all(self.store.connection_mut().await?)
            .await?;
        Ok(rows.into_iter().map(InboxRow::decode).collect())
    }

    /// Decisions still awaiting confirmation, in first-receipt order.
    pub async fn pending_receipts(
        &mut self,
    ) -> Result<StoreScan<Vec<InboxReceipt>>, InboxStoreError> {
        let rows = indexed_inbox_rows!(pending_receipts)
            .fetch_all(self.store.connection_mut().await?)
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

#[cfg(test)]
#[path = "inbox_index_query_plan_test.rs"]
mod tests;
