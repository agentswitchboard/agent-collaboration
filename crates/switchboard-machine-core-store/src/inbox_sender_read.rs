//! Resolve only the sender envelopes for messages selected by the recipient's inbox read.
use super::{InboxStore, InboxStoreError, RowCorruption, RowCorruptionReason, StoreScan};
use std::collections::BTreeMap;
use workspace_ids::MessageId;
use workspace_model::{ResolvedSender, central_mail::MessageRecord};

impl InboxStore {
    pub async fn resolved_senders(
        &mut self,
        messages: &[MessageRecord],
    ) -> Result<StoreScan<BTreeMap<MessageId, ResolvedSender>>, InboxStoreError> {
        let mut scan = StoreScan {
            healthy: BTreeMap::new(),
            corrupt_rows: Vec::new(),
        };
        if messages.is_empty() {
            return Ok(scan);
        }
        let keys =
            serde_json::to_string(&messages.iter().map(|m| &m.message_id).collect::<Vec<_>>())?;
        let rows = sqlx::query!(
            r#"SELECT message_id, CAST(resolved_sender_json AS BLOB) AS "sender!: Vec<u8>",
                      typeof(resolved_sender_json) = 'text' AS "is_text!: bool"
               FROM inbox_messages
               WHERE message_id IN (SELECT value FROM json_each(?))
                 AND resolved_sender_json IS NOT NULL"#,
            keys,
        )
        .fetch_all(self.store.connection_mut().await?)
        .await?;
        for row in rows {
            let reason = if !row.is_text {
                RowCorruptionReason::InvalidStorageType
            } else if let Ok(id) = row.message_id.parse() {
                if let Ok(sender) = serde_json::from_slice(&row.sender) {
                    scan.healthy.insert(id, sender);
                    continue;
                }
                RowCorruptionReason::InvalidJson
            } else {
                RowCorruptionReason::InvalidIdentifier
            };
            scan.corrupt_rows.push(RowCorruption {
                key: row.message_id,
                field: "resolved_sender_json",
                reason,
            });
        }
        Ok(scan)
    }
}
