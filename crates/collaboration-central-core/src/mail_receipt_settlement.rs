//! Receipt admission and ordered publication for one machine-link frame.
use crate::WorkspaceRuntime;
#[cfg(feature = "test-support")]
use crate::mail_receipt_outcome::ReceiptClaimProbe;
use crate::mail_receipt_outcome::{
    MailReceiptBatchSettlement, MailReceiptItemOutcome, MailReceiptSettlementItem, ReceiptProgress,
};
use central_link_protocol::{MachineLinkCloseCode, Receipt};
use central_storage::StoreFailure;
use fleet_contracts::MachineConnectionAttachment;
use fleet_mail::{
    ApplyReceiptBatch, DirectWriteFailure, MailReceiptPayload, SettledReceiptItem,
    SettledReceiptOutcome,
};
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
#[cfg(feature = "test-support")]
use workspace_ids::MessageId;

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub async fn apply_delivery_receipts(
        &self,
        connection: &MachineConnectionAttachment,
        receipts: &[Receipt],
    ) -> fleet_engine::Answer<Result<MailReceiptBatchSettlement, StoreFailure>> {
        if receipts.is_empty() {
            return fleet_engine::Answer::plain(Ok(
                MailReceiptBatchSettlement::Settled(Vec::new()),
            ));
        }
        let mut progress = ReceiptProgress::default();
        let turns = fleet_runtime::ReplyTurns::default();
        let turn = self
            .execution
            .take_central_turn()
            .await
            .before_reply(&turns);
        let attempt = self.write_receipts(connection, receipts, true).await;
        let result = match attempt {
            Ok(Err(failure)) if receipts.len() > 1 => {
                // A corrupt later item must not strand the healthy prefix on every replay.
                progress.batch_answer_lost = matches!(failure, DirectWriteFailure::AnswerLost);
                let result = self
                    .retry_receipts(connection, receipts, &mut progress)
                    .await;
                drop(turn);
                result
            }
            other => {
                drop(turn);
                other
                    .and_then(|written| written.map_err(StoreFailure::from))
                    .map(|batch| match batch {
                        ApplyReceiptBatch::AuthorityLapsed(cause) => {
                            MailReceiptBatchSettlement::AuthorityLapsed(cause)
                        }
                        ApplyReceiptBatch::Settled(items) => MailReceiptBatchSettlement::Settled(
                            self.publish_receipts(items, &mut progress),
                        ),
                    })
            }
        };
        #[cfg(feature = "test-support")]
        for message_id in &progress.applied_ids {
            self.execution
                .pause_points()
                .reached_engine(
                    fleet_runtime::PausePoint::AfterEngineCommit,
                    message_id.as_str(),
                )
                .await;
        }
        // A lost commit can make every retry a no-op while still moving the alarm.
        let after_reply = if progress.batch_answer_lost
            || !progress.applied_ids.is_empty()
            || matches!(result, Err(StoreFailure::AnswerLost))
        {
            self.prepare_after_reply()
                .await
                .map(|work| work.with_turns(turns))
        } else {
            None
        };
        fleet_engine::Answer {
            answer: result,
            after_reply,
        }
    }

    async fn retry_receipts(
        &self,
        connection: &MachineConnectionAttachment,
        receipts: &[Receipt],
        progress: &mut ReceiptProgress,
    ) -> Result<MailReceiptBatchSettlement, StoreFailure> {
        let mut settled = Vec::with_capacity(receipts.len());
        for receipt in receipts {
            match self
                .write_receipts(connection, std::slice::from_ref(receipt), false)
                .await??
            {
                ApplyReceiptBatch::AuthorityLapsed(cause) => {
                    return Ok(MailReceiptBatchSettlement::AuthorityLapsed(cause));
                }
                ApplyReceiptBatch::Settled(items) => {
                    settled.extend(self.publish_receipts(items, progress))
                }
            }
        }
        Ok(MailReceiptBatchSettlement::Settled(settled))
    }

    // Only failures of the transaction itself trigger per-item retry.
    async fn write_receipts(
        &self,
        connection: &MachineConnectionAttachment,
        receipts: &[Receipt],
        _initial_attempt: bool,
    ) -> Result<Result<ApplyReceiptBatch, DirectWriteFailure>, StoreFailure> {
        if connection.organization_id() != self.execution.organization() {
            return Ok(Ok(ApplyReceiptBatch::AuthorityLapsed(
                MachineLinkCloseCode::Inactive,
            )));
        }
        fleet_machine_login::link_authority::validate_shape(connection)?;
        let time = self
            .machine_login_time(connection.organization_id())
            .await?;
        let payloads = receipts
            .iter()
            .map(|receipt| {
                (
                    receipt.message_id.clone(),
                    MailReceiptPayload {
                        kind: receipt.kind.clone(),
                        target_generation: receipt.target_generation,
                    },
                )
            })
            .collect();
        let batch = match self
            .machine_login_service()
            .restore_receipt_batch(connection, time, payloads)
            .await?
        {
            Ok(batch) => batch,
            Err(refusal) => return Ok(Ok(ApplyReceiptBatch::AuthorityLapsed(refusal.close))),
        };
        #[cfg(feature = "test-support")]
        if _initial_attempt {
            self.execution
                .pause_points()
                .reached_central(fleet_runtime::PausePoint::BeforeReceiptTransaction)
                .await;
        }
        let mut written = self
            .direct_messages
            .apply_receipt_batch(batch, self.execution.shared_ids())
            .await;
        if let Ok(ApplyReceiptBatch::Settled(items)) = &mut written {
            for item in items {
                self.publish_wake_changes(std::mem::take(&mut item.wake_changes));
            }
        }
        #[cfg(feature = "test-support")]
        if matches!(written, Ok(ApplyReceiptBatch::Settled(_)))
            && self
                .lose_receipt_answer
                .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            return Ok(Err(DirectWriteFailure::AnswerLost));
        }
        Ok(written)
    }

    fn publish_receipts(
        &self,
        items: Vec<SettledReceiptItem>,
        progress: &mut ReceiptProgress,
    ) -> Vec<MailReceiptSettlementItem> {
        items
            .into_iter()
            .map(|item| {
                let outcome = match item.outcome {
                    SettledReceiptOutcome::Applied {
                        ready,
                        retired_recipient,
                    } => {
                        if let Some(machine) = retired_recipient {
                            (self.mail_claim_retired)(machine);
                        }
                        if let Some(ready) = ready {
                            (self.mail_delivery_ready)(ready);
                        }
                        progress.applied_ids.push(item.message_id.clone());
                        MailReceiptItemOutcome::Applied
                    }
                    SettledReceiptOutcome::Stop(result) => MailReceiptItemOutcome::Stop(result),
                };
                MailReceiptSettlementItem {
                    message_id: item.message_id,
                    outcome,
                }
            })
            .collect()
    }
}

#[cfg(feature = "test-support")]
impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub fn lose_next_receipt_answer(&self) {
        self.lose_receipt_answer
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn after_event_count(&self) -> usize {
        self.after_event_calls
            .load(std::sync::atomic::Ordering::Relaxed)
    }
}

#[cfg(feature = "test-support")]
impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub fn arm_receipt_claim(&self, id: MessageId) {
        *self
            .receipt_probe
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = ReceiptClaimProbe::Armed(id);
    }

    // Only direct messages normally hold claims. Put a matching claim on a notice
    // in the fixture so a mistaken NotApplicable release is observable.
    pub fn seed_receipt_claim(
        &self,
        offers: &mut central_link_protocol::SocketDirectMailOffers,
        receipts: &[Receipt],
    ) {
        let probe = self
            .receipt_probe
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let ReceiptClaimProbe::Armed(id) = &*probe
            && let Some(request) = receipts.iter().find(|r| &r.message_id == id)
            && let Ok(now) = self.execution.now()
        {
            let _ = offers.claim(id, now, request.target_generation);
        }
    }

    pub fn observe_receipt_claim(&self, offers: &central_link_protocol::SocketDirectMailOffers) {
        let mut probe = self
            .receipt_probe
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let ReceiptClaimProbe::Armed(id) = &*probe {
            *probe = ReceiptClaimProbe::Observed(offers.is_claimed(id));
        }
    }

    pub fn receipt_claim_retained(&self) -> bool {
        matches!(
            *self
                .receipt_probe
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            ReceiptClaimProbe::Observed(true)
        )
    }
}
