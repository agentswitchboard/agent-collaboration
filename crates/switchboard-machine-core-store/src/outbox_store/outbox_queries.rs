//! Caller-scoped reads and selection of pending writes.
use super::{
    MacOutbox, OutboxStoreError, UnansweredOutboxClaim,
    outbox_row_state::{OutboxPhase, OutboxRowState},
    outbox_rows::{
        OutboxRow, corrupt_row, decode_owned_row, in_flight_rows, outbox_content,
        read_owned_outbox, waiting_rows,
    },
};
use crate::OutboxRequestKey;
use crate::{
    OutboxRequestStatus, OutgoingOutcome, OutgoingWrite, PendingWrite, PendingWriteState,
    RowCorruption, RowCorruptionReason, StoreScan, StoredSenderOutcome,
    outbox_item_state::OutboxItemState, outbox_settlement::SettledWrite,
};
use sqlx::Row;
use std::future::poll_fn;
use workspace_ids::RequestId;
use workspace_model::Caller;

impl MacOutbox<'_> {
    pub async fn scoped_request_status(
        &mut self,
        caller: &Caller,
        key: &OutboxRequestKey,
    ) -> Result<OutboxRequestStatus, OutboxStoreError> {
        let Some(stored) =
            read_owned_outbox(self.store.connection_mut().await?, caller, &key.request_id).await?
        else {
            return Ok(OutboxRequestStatus::NotFound);
        };
        Ok(if stored.phase.request_scope() == key.scope {
            stored.status()
        } else {
            OutboxRequestStatus::NotFound
        })
    }

    /// The earliest expiry among waiting writes, even without a connection.
    pub async fn earliest_deadline(&mut self) -> Result<StoreScan<Option<i64>>, OutboxStoreError> {
        Ok(waiting_rows(self.store.connection_mut().await?)
            .await?
            .map_healthy(|rows| rows.into_iter().map(|row| row.deadline_ms).min()))
    }
    /// The caller's own writes not yet resolved, oldest first: unsent, sent
    /// with a lost answer (or still in flight), and answered ones the read
    /// layer drops once it sees their created ids. A late refusal replaces the
    /// unconfirmed cancellation in this view; ordinary refusals are excluded.
    pub async fn pending_for(
        &mut self,
        caller: &Caller,
    ) -> Result<Vec<PendingWrite>, OutboxStoreError> {
        let caller_json = serde_json::to_string(caller)?;
        let mut rows = sqlx::query(PENDING)
            .bind(caller_json)
            .fetch(self.store.connection_mut().await?);
        let mut pending = Vec::new();
        while let Some(row) = poll_fn(|context| rows.as_mut().poll_next(context))
            .await
            .transpose()?
        {
            match owned_view(&row, caller).and_then(pending_write) {
                Ok(write) => pending.push(write),
                Err(_) => warn_invalid_write(),
            }
        }
        Ok(pending)
    }

    /// The caller's recorded results, newest known answer first, followed by results with no answer time.
    pub async fn outgoing_for(
        &mut self,
        caller: &Caller,
        limit: u16,
    ) -> Result<Vec<OutgoingWrite>, OutboxStoreError> {
        let caller_json = serde_json::to_string(caller)?;
        // Stop after the requested number of readable answers. A corrupt row at the
        // front of the index must not use up the caller's limit.
        let mut rows = sqlx::query(OUTGOING)
            .bind(caller_json)
            .fetch(self.store.connection_mut().await?);
        let mut outgoing = Vec::new();
        while outgoing.len() < usize::from(limit) {
            let Some(row) = poll_fn(|context| rows.as_mut().poll_next(context))
                .await
                .transpose()?
            else {
                break;
            };
            match owned_view(&row, caller).and_then(outgoing_write) {
                Ok(write) => outgoing.push(write),
                Err(_) => warn_invalid_write(),
            }
        }
        Ok(outgoing)
    }

    /// Writes waiting to be sent (never sent, or sent with a lost answer), with
    /// their receipt marks, to load the flush reducer.
    #[cfg(test)]
    pub(crate) async fn waiting(
        &mut self,
    ) -> Result<StoreScan<Vec<(i64, RequestId)>>, OutboxStoreError> {
        Ok(waiting_rows(self.store.connection_mut().await?)
            .await?
            .map_healthy(|rows| {
                let mut results: Vec<_> = rows
                    .into_iter()
                    .map(|row| (row.flush_at_ms, row.request))
                    .collect();
                results.sort();
                results
            }))
    }

    /// Claims awaiting an answer, for custody to reconcile after reopen.
    pub async fn sent_without_answer(
        &mut self,
    ) -> Result<StoreScan<Vec<UnansweredOutboxClaim>>, OutboxStoreError> {
        let StoreScan {
            healthy,
            mut corrupt_rows,
        } = in_flight_rows(self.store.connection_mut().await?).await?;
        let mut claims = Vec::with_capacity(healthy.len());
        for row in healthy {
            let Some(write) = row.phase.into_queued() else {
                corrupt_rows.push(RowCorruption {
                    key: row.request.to_string(),
                    field: "payload_json",
                    reason: RowCorruptionReason::InconsistentState,
                });
                continue;
            };
            let Some(content) = write.content() else {
                corrupt_rows.push(RowCorruption {
                    key: row.request.to_string(),
                    field: "payload_json",
                    reason: RowCorruptionReason::UnsupportedOperation,
                });
                continue;
            };
            claims.push(UnansweredOutboxClaim {
                key: OutboxRequestKey {
                    request_id: row.request,
                    scope: content.target.request_scope(),
                },
                caller: row.caller,
                target: content.target,
                deadline_ms: row.deadline_ms,
                payload: write,
                notify_sender: row.notify_sender,
            });
        }
        claims.sort_unstable_by(|first, second| first.key.request_id.cmp(&second.key.request_id));
        Ok(StoreScan {
            healthy: claims,
            corrupt_rows,
        })
    }

    pub async fn earliest_waiting(&mut self) -> Result<StoreScan<Option<i64>>, OutboxStoreError> {
        Ok(waiting_rows(self.store.connection_mut().await?)
            .await?
            .map_healthy(|rows| rows.into_iter().map(|row| row.flush_at_ms).min()))
    }

    /// A retained sender outcome, scoped to the original caller and request.
    pub async fn sender_outcome(
        &mut self,
        caller: &Caller,
        request: &RequestId,
    ) -> Result<Option<StoredSenderOutcome>, OutboxStoreError> {
        let row = read_owned_outbox(self.store.connection_mut().await?, caller, request).await?;
        Ok(row.and_then(|row| row.phase.profile()?.delivery_outcome.clone()))
    }
}

const PENDING: &str = "SELECT rowid AS row_id, * FROM outbox_items
 WHERE caller_json = ? AND item_state <> 'refused' ORDER BY created_at,request_id";
const OUTGOING: &str = "SELECT rowid AS row_id, * FROM outbox_items
 WHERE caller_json = ? AND (item_state IN ('answered','refused') OR (item_state='unconfirmed' AND outcome_json IS NOT NULL))
 ORDER BY CASE WHEN item_state='unconfirmed' THEN NULL ELSE updated_at END DESC, request_id DESC";

fn warn_invalid_write() {
    tracing::warn!(
        table = "outbox_items",
        row_id = "unreadable",
        reason = "invalid_write"
    );
}

// Read TEXT as String before passing bytes to the shared state decoder. Reading
// Vec<u8> directly would accept a BLOB containing otherwise valid JSON.
fn owned_view(
    row: &sqlx::sqlite::SqliteRow,
    caller: &Caller,
) -> Result<OutboxRowState, OutboxStoreError> {
    let raw = OutboxRow {
        request_id: row.try_get::<String, _>("request_id")?.into_bytes(),
        caller_json: row.try_get::<String, _>("caller_json")?.into_bytes(),
        payload_json: row.try_get::<String, _>("payload_json")?.into_bytes(),
        item_state: row.try_get::<String, _>("item_state")?.into_bytes(),
        outcome_json: row
            .try_get::<Option<String>, _>("outcome_json")?
            .map(String::into_bytes),
        flush_at_ms: row.try_get("flush_at_ms")?,
        created_at: row.try_get("created_at")?,
        expires_at_ms: row.try_get("expires_at_ms")?,
        updated_at: row.try_get("updated_at")?,
        notify_sender: row.try_get("notify_sender")?,
        row_id: row.try_get("row_id")?,
        key_is_text: true,
        integer_fault: 0,
    };
    decode_owned_row(&raw, caller)
}

fn pending_write(stored: OutboxRowState) -> Result<PendingWrite, OutboxStoreError> {
    let (target, state) = match stored.phase {
        OutboxPhase::InOutbox(payload) => {
            let content = outbox_content(stored.request.as_str(), &payload)?;
            (
                content.target,
                PendingWriteState::Unsent { body: content.body },
            )
        }
        OutboxPhase::SentAnswerLost(payload)
        | OutboxPhase::Sent(payload)
        | OutboxPhase::Resent(payload) => {
            let content = outbox_content(stored.request.as_str(), &payload)?;
            let body = content.body;
            (content.target, PendingWriteState::SentAnswerLost { body })
        }
        OutboxPhase::Answered(profile, reply)
        | OutboxPhase::Unconfirmed(profile, Some(SettledWrite::Answered(reply))) => {
            (profile.target, PendingWriteState::Answered(reply))
        }
        OutboxPhase::Unconfirmed(profile, Some(SettledWrite::Refused(refusal))) => {
            (profile.target, PendingWriteState::Refused(refusal))
        }
        OutboxPhase::NotSent(profile) => (
            profile.target,
            PendingWriteState::Cancelled {
                reason: crate::OutboxCancellation::NotSentWithin15Minutes,
            },
        ),
        OutboxPhase::Unconfirmed(profile, None) => (
            profile.target,
            PendingWriteState::Cancelled {
                reason: crate::OutboxCancellation::NotConfirmedWithin15Minutes,
            },
        ),
        OutboxPhase::Refused(..) => {
            return Err(corrupt_row(stored.request.as_str(), "item_state"));
        }
    };
    Ok(PendingWrite {
        request_id: stored.request,
        target,
        flush_at_ms: stored.flush_at_ms,
        state,
    })
}

fn outgoing_write(stored: OutboxRowState) -> Result<OutgoingWrite, OutboxStoreError> {
    let answered_at_ms =
        (stored.phase.item_state() != OutboxItemState::Unconfirmed).then_some(stored.updated_at_ms);
    let (target, outcome) = match stored.phase {
        OutboxPhase::Answered(profile, reply)
        | OutboxPhase::Unconfirmed(profile, Some(SettledWrite::Answered(reply))) => {
            (profile.target, OutgoingOutcome::Answered(reply))
        }
        OutboxPhase::Refused(profile, reason)
        | OutboxPhase::Unconfirmed(profile, Some(SettledWrite::Refused(reason))) => {
            (profile.target, OutgoingOutcome::Refused(reason))
        }
        OutboxPhase::NotSent(_) | OutboxPhase::Unconfirmed(_, None) => {
            return Err(corrupt_row(stored.request.as_str(), "item_state"));
        }
        OutboxPhase::InOutbox(_)
        | OutboxPhase::SentAnswerLost(_)
        | OutboxPhase::Sent(_)
        | OutboxPhase::Resent(_) => {
            return Err(corrupt_row(stored.request.as_str(), "payload_json"));
        }
    };
    Ok(OutgoingWrite {
        request_id: stored.request,
        target,
        outcome,
        answered_at_ms,
    })
}

#[cfg(test)]
#[path = "outbox_views_cost_test.rs"]
mod cost_tests;
