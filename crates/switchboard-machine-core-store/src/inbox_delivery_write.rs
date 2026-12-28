//! Commit an offer or upgrade its attachment generation in one transaction.
use super::{
    DirectHandoff, HandoffReceiptState, HandoffState, InboxDecision, InboxOfferExpiry,
    InboxRowState, InboxStore, InboxStoreError, ReceiptConfirmation, RecordDelivery, WakeHandoff,
    read_delivery, validate_write_timestamp,
};
use sqlite_storage_maintenance::TransactionStart;
use workspace_model::{ResolvedSender, central_mail::MessageRecord};
impl InboxStore {
    /// Commits the first decision, payload and expiry in one transaction.
    pub async fn record_delivery(
        &mut self,
        message: &MessageRecord,
        decision: InboxDecision,
        arrival_ms: i64,
        expiry: InboxOfferExpiry,
    ) -> Result<RecordDelivery, InboxStoreError> {
        self.record_delivery_with_generation(message, decision, arrival_ms, expiry, None)
            .await
    }

    /// Commits the first decision, payload, expiry and optional target attachment generation.
    pub async fn record_delivery_with_generation(
        &mut self,
        message: &MessageRecord,
        decision: InboxDecision,
        arrival_ms: i64,
        expiry: InboxOfferExpiry,
        target_generation: Option<u64>,
    ) -> Result<RecordDelivery, InboxStoreError> {
        self.record_delivery_with_sender(
            message,
            decision,
            arrival_ms,
            expiry,
            target_generation,
            None,
        )
        .await
    }

    /// Store the envelope with its accepted payload. Receipt-only retries keep the original pair.
    pub async fn record_delivery_with_sender(
        &mut self,
        message: &MessageRecord,
        decision: InboxDecision,
        arrival_ms: i64,
        expiry: InboxOfferExpiry,
        target_generation: Option<u64>,
        sender: Option<&ResolvedSender>,
    ) -> Result<RecordDelivery, InboxStoreError> {
        validate_write_timestamp(arrival_ms, "created_at")?;
        let sender_json = sender
            .filter(|_| decision == InboxDecision::Accepted)
            .map(serde_json::to_string)
            .transpose()?;
        let mut transaction = self.store.transaction(TransactionStart::Immediate).await?;
        let recorded = match read_delivery(&mut transaction, &message.message_id).await? {
            None => {
                let (family, expires_at) = expiry.into_parts();
                if !family.matches_payload(&message.body) {
                    return Err(InboxStoreError::OfferFamilyMismatch);
                }
                if !family.valid_expiry(arrival_ms, expires_at) {
                    return Err(InboxStoreError::InvalidExpiry);
                }
                let expires_at_ms = expires_at.map(|instant| instant.timestamp_millis());
                let payload = (decision == InboxDecision::Accepted)
                    .then(|| serde_json::to_string(message))
                    .transpose()?;
                let state = serde_json::to_string(&InboxRowState {
                    decision,
                    receipt: ReceiptConfirmation::Pending,
                    family,
                    handoff: match decision {
                        InboxDecision::Accepted => HandoffState::Pending,
                        InboxDecision::Refused { .. } => HandoffState::NotRequired,
                    },
                    target_generation,
                })?;
                sqlx::query!(
                    "INSERT INTO inbox_messages
                     (message_id, message_json, delivery_state_json, created_at, updated_at, expires_at, resolved_sender_json)
                     VALUES (?, ?, ?, ?, ?, ?, ?)",
                    message.message_id.as_str(),
                    payload,
                    state,
                    arrival_ms,
                    arrival_ms,
                    expires_at_ms,
                    sender_json,
                )
                .execute(&mut *transaction)
                .await?;
                RecordDelivery::Inserted
            }
            Some(mut delivery) => {
                let strictly_newer = target_generation.is_some_and(|incoming| {
                    delivery
                        .state
                        .target_generation
                        .is_none_or(|stored| incoming > stored)
                });
                if !strictly_newer {
                    RecordDelivery::Duplicate
                } else {
                    let (family, expires_at) = expiry.into_parts();
                    if !family.matches_payload(&message.body) {
                        return Err(InboxStoreError::OfferFamilyMismatch);
                    }
                    if !family.valid_expiry(arrival_ms, expires_at) {
                        return Err(InboxStoreError::InvalidExpiry);
                    }
                    let expires_at_ms = expires_at.map(|instant| instant.timestamp_millis());
                    let same_accepted_target = delivery.state.decision == InboxDecision::Accepted
                        && delivery
                            .message
                            .as_ref()
                            .is_some_and(|stored| stored.target == message.target);
                    if same_accepted_target {
                        delivery.state.receipt = ReceiptConfirmation::Pending;
                        delivery.state.target_generation = target_generation;
                        delivery.state.handoff = match delivery.state.handoff {
                            HandoffState::Direct {
                                state: DirectHandoff::Seen { completed_at, .. },
                            } => HandoffState::Direct {
                                state: DirectHandoff::Seen {
                                    completed_at,
                                    receipt: HandoffReceiptState::Owed,
                                },
                            },
                            HandoffState::Direct {
                                state: DirectHandoff::NoticeRefused { reason, .. },
                            } => HandoffState::Direct {
                                state: DirectHandoff::NoticeRefused {
                                    reason,
                                    receipt: HandoffReceiptState::Owed,
                                },
                            },
                            HandoffState::Wake {
                                state: WakeHandoff::Seen { completed_at, .. },
                            } => HandoffState::Wake {
                                state: WakeHandoff::Seen {
                                    completed_at,
                                    receipt: HandoffReceiptState::Owed,
                                },
                            },
                            HandoffState::Wake {
                                state: WakeHandoff::Refused { reason, .. },
                            } => HandoffState::Wake {
                                state: WakeHandoff::Refused {
                                    reason,
                                    receipt: HandoffReceiptState::Owed,
                                },
                            },
                            HandoffState::Wake {
                                state: WakeHandoff::NotKnown { .. },
                            } => HandoffState::Wake {
                                state: WakeHandoff::NotKnown {
                                    receipt: HandoffReceiptState::Owed,
                                },
                            },
                            other => other,
                        };
                        let state = serde_json::to_string(&delivery.state)?;
                        sqlx::query!(
                            "UPDATE inbox_messages
                             SET delivery_state_json = ?, created_at = ?, updated_at = ?, expires_at = ?
                             WHERE message_id = ?",
                            state,
                            arrival_ms,
                            arrival_ms,
                            expires_at_ms,
                            message.message_id.as_str(),
                        )
                        .execute(&mut *transaction)
                        .await?;
                        RecordDelivery::Upgraded {
                            decision: InboxDecision::Accepted,
                        }
                    } else {
                        let payload = (decision == InboxDecision::Accepted)
                            .then(|| serde_json::to_string(message))
                            .transpose()?;
                        let state = serde_json::to_string(&InboxRowState {
                            decision,
                            receipt: ReceiptConfirmation::Pending,
                            family,
                            handoff: match decision {
                                InboxDecision::Accepted => HandoffState::Pending,
                                InboxDecision::Refused { .. } => HandoffState::NotRequired,
                            },
                            target_generation,
                        })?;
                        sqlx::query!(
                            "UPDATE inbox_messages
                             SET message_json = ?, resolved_sender_json = ?, delivery_state_json = ?, created_at = ?, updated_at = ?, expires_at = ?
                             WHERE message_id = ?",
                            payload,
                            sender_json,
                            state,
                            arrival_ms,
                            arrival_ms,
                            expires_at_ms,
                            message.message_id.as_str(),
                        )
                        .execute(&mut *transaction)
                        .await?;
                        RecordDelivery::Upgraded { decision }
                    }
                }
            }
        };
        #[cfg(all(feature = "test-support", debug_assertions))]
        if matches!(
            recorded,
            RecordDelivery::Inserted | RecordDelivery::Upgraded { .. }
        ) && let Some(pause) = self.held_commit.take()
        {
            pause.wait_for_release().await;
        }
        transaction.commit().await?;
        Ok(recorded)
    }
}
