//! Wait evidence is advisory. Keep only acknowledged reasons for messages still waiting.
use crate::handover_notice::{NoticeDeferred, NoticeFuture};
use central_link_protocol::message_wait_rpc::{MAX_WAIT_REPORTS, ReportMessageWaits};
use router_clock::ClockInstant;
use std::collections::{BTreeMap, BTreeSet};
use switchboard_machine_core_store::DirectHandoffRow;
use workspace_ids::{MessageId, SessionRef};
use workspace_model::{
    Timestamp,
    message_wait::{MessageWaitReason, MessageWaitReport},
};

/// Only an unsupported call can use the older status query on this connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DetailFailure {
    Unsupported,
    Unavailable,
}

pub type DetailResult =
    Result<central_link_protocol::message_wait_rpc::MessageStatusDetailReply, DetailFailure>;

pub trait MessageWaitPort: Send + Sync {
    fn detail<'a>(
        &'a self,
        sender: &'a SessionRef,
        message: MessageId,
        deadline: ClockInstant,
    ) -> NoticeFuture<'a, DetailResult>;

    fn report(&self, batch: ReportMessageWaits, deadline: ClockInstant) -> NoticeFuture<'_, bool>;
}

#[derive(Default)]
pub(crate) struct MessageWaits {
    reported: BTreeMap<MessageId, MessageWaitReason>,
    changes: Vec<MessageWaitReport>,
}

impl MessageWaits {
    pub(crate) fn start_mark(&mut self, rows: &[DirectHandoffRow]) {
        let waiting: BTreeSet<_> = rows.iter().map(|row| &row.message_id).collect();
        self.reported.retain(|id, _| waiting.contains(id));
        self.changes.clear();
    }

    pub(crate) fn deferred(
        &mut self,
        rows: &[DirectHandoffRow],
        deferred: NoticeDeferred,
        observed_at: Timestamp,
    ) {
        let reason = match deferred {
            NoticeDeferred::UnprovedRecipient => return,
            NoticeDeferred::NoWayIn => MessageWaitReason::NoWayIn,
            NoticeDeferred::NotOpen => MessageWaitReason::NotOpen,
            NoticeDeferred::WaitingForApproval => MessageWaitReason::WaitingForApproval,
            NoticeDeferred::WaitingForSession | NoticeDeferred::RunChanged => {
                MessageWaitReason::Busy
            }
        };
        for row in rows {
            if row.delivery_receipt_confirmed
                && observed_at < row.expires_at
                && self.reported.get(&row.message_id) != Some(&reason)
            {
                self.changes.push(MessageWaitReport {
                    message_id: row.message_id.clone(),
                    reason,
                    observed_at,
                });
            }
        }
    }

    pub(crate) async fn flush(&mut self, port: &dyn MessageWaitPort, deadline: ClockInstant) {
        for chunk in self.changes.chunks(MAX_WAIT_REPORTS) {
            let Some(batch) = ReportMessageWaits::new(chunk.to_vec()) else {
                return;
            };
            if !port.report(batch, deadline).await {
                return;
            }
            for report in chunk {
                self.reported
                    .insert(report.message_id.clone(), report.reason);
            }
        }
    }
}

#[cfg(test)]
#[path = "message_waits_test.rs"]
mod tests;
