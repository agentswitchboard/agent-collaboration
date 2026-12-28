#![forbid(unsafe_code)]
//! Project retained notices onto the sender's outbox before acknowledging delivery.

use super::outbox_driver::{AppliedSenderNotice, BatchDispatchError, OutboxWorkError};
use super::{CustodyLink, CustodyLinkError, SenderNoticeProjection};
use crate::custody_status::retained_delivery_notice;
use switchboard_machine_core_store::{OutboxStoreError, StoredSenderOutcome};
use workspace_ids::MessageId;
use workspace_model::Caller;

impl CustodyLink {
    pub(crate) async fn project_sender_notices(&mut self) -> SenderNoticeProjection {
        let mut projected = SenderNoticeProjection::default();
        let retained = self.inbox.lock().await.pending_sender_notices().await;
        let records = match retained {
            Ok(records) => records,
            Err(error) => {
                projected.errors.push(error.into());
                return projected;
            }
        };
        for record in records {
            let Some((caller, notice)) = retained_delivery_notice(&record) else {
                continue;
            };
            let applied = match self.apply_sender_notice(&caller, &notice).await {
                Ok(applied) => applied,
                Err(
                    error @ (OutboxStoreError::DeliveryOutcomeMismatch { .. }
                    | OutboxStoreError::ContradictoryFinalOutcome { .. }),
                ) => {
                    projected
                        .report
                        .issues
                        .push(BatchDispatchError::StoreMember {
                            request: notice.request_id.clone(),
                            error,
                        });
                    false
                }
                Err(error) => {
                    projected.errors.push(OutboxWorkError::Store(error).into());
                    continue;
                }
            };
            projected.completable.push(record.message_id);
            if applied {
                let notify_sender = self
                    .outbox_driver
                    .work
                    .outbox_storage()
                    .should_notify_sender(&caller, &notice.request_id)
                    .await
                    .unwrap_or(true);
                projected.report.sender_notices.push(AppliedSenderNotice {
                    caller,
                    notice,
                    notify_sender,
                });
            }
        }
        projected
    }

    pub(crate) async fn complete_sender_notices(
        &mut self,
        ids: Vec<MessageId>,
    ) -> Vec<CustodyLinkError> {
        let mut inbox = self.inbox.lock().await;
        let mut errors = Vec::new();
        for id in ids {
            if let Err(error) = inbox.finish_sender_notice(&id).await {
                errors.push(error.into());
            }
        }
        errors
    }

    async fn apply_sender_notice(
        &mut self,
        caller: &Caller,
        notice: &StoredSenderOutcome,
    ) -> Result<bool, OutboxStoreError> {
        let now_ms = self.outbox_driver.work.local_now_ms();
        let store = self.outbox_driver.work.outbox_storage();
        match store.record_sender_delivery(caller, notice, now_ms).await {
            Ok(applied) => Ok(applied),
            Err(error) => match store.sender_outcome(caller, &notice.request_id).await {
                Ok(Some(stored)) if &stored == notice => Ok(true),
                _ => Err(error),
            },
        }
    }
}
