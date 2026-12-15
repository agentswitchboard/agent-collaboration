//! Plan sourced notices for their applying batches.
use crate::message_insert::plan_queued_notice_message;
use central_storage::{GuardedStatement, StoreFailure};
use fleet_contracts::MailDeliveryReady;

use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_ids::SessionRef;
use workspace_model::{
    Timestamp,
    central_mail::{
        MessageBody, MessageRecord, MessageSender, MessageState, NoticeItem, NoticeSource,
    },
};

/// Plan a sourced notice and a readiness hint for the same record.
///
/// Offer the hint only after the batch applies. On a source conflict the
/// INSERT leaves the existing row in place, and the hint names the new ID
/// whose row was never inserted. Delivery rechecks that ID.
pub fn plan_sourced_notice(
    target: SessionRef,
    items: Vec<NoticeItem>,
    source: NoticeSource,
    now: Timestamp,
    mut mint_id: impl FnMut() -> Result<String, StoreFailure>,
) -> Result<(Vec<GuardedStatement>, MailDeliveryReady), StoreFailure> {
    let message = MessageRecord {
        message_id: mint_id()?.parse().map_err(|_| corrupt("minted id"))?,
        sender: MessageSender::Central,
        target,
        body: MessageBody::Notice { items },
        state: MessageState::Queued,
        source: Some(source),
        created_at: now,
        updated_at: now,
    };
    let statements = plan_queued_notice_message(&message, &mut mint_id)?;
    Ok((statements, (&message).into()))
}

#[cfg(test)]
#[path = "request_plan_test.rs"]
mod tests;
