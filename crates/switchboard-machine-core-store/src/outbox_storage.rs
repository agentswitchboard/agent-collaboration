//! The storage the central link driver keeps its outbox in. Production is
//! machine_local.sqlite through MacOutbox. Contract cases exercise the storage
//! API independently of link scheduling.
#[cfg(test)]
use crate::outbox_store::StoredOutboxWrite;
use crate::outbox_store::{
    ClaimedBatch, MacOutbox, NewOutboxItem, OutboxInsert, OutboxStoreError, UnansweredOutboxClaim,
};
use crate::{
    EndedWrite, OutboxRequestStatus, OutboxWriteOutcome, OutgoingWrite, PendingWrite, StoreScan,
    StoredSenderOutcome,
};
use crate::{MachineLocalStore, OutboxRequestKey};
use std::{collections::BTreeSet, future::Future, pin::Pin};
use workspace_ids::RequestId;
use workspace_model::Caller;

pub type OutboxFuture<'call, T> =
    Pin<Box<dyn Future<Output = Result<T, OutboxStoreError>> + Send + 'call>>;

/// Every outbox operation the driver makes, with MacOutbox's meaning.
pub trait OutboxStorage: Send {
    fn insert<'call>(
        &'call mut self,
        item: &'call NewOutboxItem,
        now: i64,
    ) -> OutboxFuture<'call, OutboxInsert>;
    fn request_status<'call>(
        &'call mut self,
        caller: &'call Caller,
        request: &'call RequestId,
    ) -> OutboxFuture<'call, OutboxRequestStatus>;
    fn scoped_request_status<'call>(
        &'call mut self,
        caller: &'call Caller,
        key: &'call OutboxRequestKey,
    ) -> OutboxFuture<'call, OutboxRequestStatus>;
    fn pending_for<'call>(
        &'call mut self,
        caller: &'call Caller,
    ) -> OutboxFuture<'call, Vec<PendingWrite>>;
    fn outgoing_for<'call>(
        &'call mut self,
        caller: &'call Caller,
        limit: u16,
    ) -> OutboxFuture<'call, Vec<OutgoingWrite>>;
    fn delete_ended_before_retention(&mut self, now: i64) -> OutboxFuture<'_, StoreScan<u64>>;
    #[cfg(test)]
    fn waiting(&mut self) -> OutboxFuture<'_, StoreScan<Vec<(i64, RequestId)>>>;
    /// The earliest receipt mark among waiting writes.
    fn earliest_waiting(&mut self) -> OutboxFuture<'_, StoreScan<Option<i64>>>;
    /// The earliest expiry among waiting writes, even when the link is down.
    fn earliest_deadline(&mut self) -> OutboxFuture<'_, StoreScan<Option<i64>>>;
    /// Claims up to `limit` due writes with deadlines strictly after
    /// `required_deadline_after_ms`, and ends waiting writes due for expiry at `now_ms`.
    /// Excluded requests are neither claimed nor expired by this call.
    fn claim_next_batch<'call>(
        &'call mut self,
        mark_ms: i64,
        limit: u16,
        now_ms: i64,
        required_deadline_after_ms: i64,
        excluded_request_ids: &'call BTreeSet<RequestId>,
    ) -> OutboxFuture<'call, StoreScan<ClaimedBatch>>;
    /// Ends every waiting write past its deadline.
    fn end_overdue(&mut self, now: i64) -> OutboxFuture<'_, StoreScan<Vec<EndedWrite>>>;
    /// Ends overdue claims except those with a live batch ticket.
    fn end_overdue_orphans<'call>(
        &'call mut self,
        now_ms: i64,
        live_request_ids: &'call BTreeSet<RequestId>,
    ) -> OutboxFuture<'call, StoreScan<Vec<EndedWrite>>>;
    /// Recover the original acceptance and retain the typed late delivery fact.
    /// True means the caller's pending inbox handoff can notify its sink.
    fn record_sender_delivery<'call>(
        &'call mut self,
        caller: &'call Caller,
        notice: &'call StoredSenderOutcome,
        now: i64,
    ) -> OutboxFuture<'call, bool>;
    fn sender_outcome<'call>(
        &'call mut self,
        caller: &'call Caller,
        request: &'call RequestId,
    ) -> OutboxFuture<'call, Option<StoredSenderOutcome>>;
    fn should_notify_sender<'call>(
        &'call mut self,
        caller: &'call Caller,
        request: &'call RequestId,
    ) -> OutboxFuture<'call, bool>;
    /// Operator read of the durable claims custody must reconcile.
    fn sent_without_answer(&mut self) -> OutboxFuture<'_, StoreScan<Vec<UnansweredOutboxClaim>>>;
    #[cfg(test)]
    fn mark_sent<'call>(
        &'call mut self,
        requests: &'call [RequestId],
        now: i64,
    ) -> OutboxFuture<'call, Vec<StoredOutboxWrite>>;
    fn record_outcome<'call>(
        &'call mut self,
        request: &'call RequestId,
        outcome: &'call OutboxWriteOutcome,
        now: i64,
    ) -> OutboxFuture<'call, ()>;
    /// Records a permanent result after an unconfirmed cutoff.
    fn record_late_outcome<'call>(
        &'call mut self,
        request: &'call RequestId,
        outcome: &'call OutboxWriteOutcome,
    ) -> OutboxFuture<'call, ()>;
    fn return_not_transmitted<'call>(
        &'call mut self,
        request: &'call RequestId,
        now: i64,
    ) -> OutboxFuture<'call, ()>;
    /// Sent writes back to waiting; one past its deadline ends instead.
    fn return_unanswered<'call>(
        &'call mut self,
        requests: &'call [RequestId],
        now: i64,
    ) -> OutboxFuture<'call, StoreScan<Vec<EndedWrite>>>;
}

/// The production outbox: machine_local.sqlite, through MacOutbox. A separate
/// owner type so machine_local_store does not depend on outbox_store.
pub struct MachineLocalOutbox {
    store: std::sync::Arc<tokio::sync::Mutex<MachineLocalStore>>,
}

impl MachineLocalOutbox {
    #[must_use]
    pub fn new(store: MachineLocalStore) -> Self {
        Self::shared(std::sync::Arc::new(tokio::sync::Mutex::new(store)))
    }
    pub fn shared(store: std::sync::Arc<tokio::sync::Mutex<MachineLocalStore>>) -> Self {
        Self { store }
    }
}

impl OutboxStorage for MachineLocalOutbox {
    fn scoped_request_status<'call>(
        &'call mut self,
        caller: &'call Caller,
        key: &'call OutboxRequestKey,
    ) -> OutboxFuture<'call, OutboxRequestStatus> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .scoped_request_status(caller, key)
                .await
        })
    }
    fn insert<'call>(
        &'call mut self,
        item: &'call NewOutboxItem,
        now: i64,
    ) -> OutboxFuture<'call, OutboxInsert> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .insert(item, now)
                .await
        })
    }
    fn request_status<'call>(
        &'call mut self,
        caller: &'call Caller,
        request: &'call RequestId,
    ) -> OutboxFuture<'call, OutboxRequestStatus> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .request_status(caller, request)
                .await
        })
    }
    fn pending_for<'call>(
        &'call mut self,
        caller: &'call Caller,
    ) -> OutboxFuture<'call, Vec<PendingWrite>> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .pending_for(caller)
                .await
        })
    }
    fn outgoing_for<'call>(
        &'call mut self,
        caller: &'call Caller,
        limit: u16,
    ) -> OutboxFuture<'call, Vec<OutgoingWrite>> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .outgoing_for(caller, limit)
                .await
        })
    }
    fn delete_ended_before_retention(&mut self, now: i64) -> OutboxFuture<'_, StoreScan<u64>> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .delete_ended_before_retention(now)
                .await
        })
    }
    #[cfg(test)]
    fn waiting(&mut self) -> OutboxFuture<'_, StoreScan<Vec<(i64, RequestId)>>> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .waiting()
                .await
        })
    }
    fn earliest_waiting(&mut self) -> OutboxFuture<'_, StoreScan<Option<i64>>> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .earliest_waiting()
                .await
        })
    }
    fn earliest_deadline(&mut self) -> OutboxFuture<'_, StoreScan<Option<i64>>> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .earliest_deadline()
                .await
        })
    }
    fn claim_next_batch<'call>(
        &'call mut self,
        mark_ms: i64,
        limit: u16,
        now_ms: i64,
        required_deadline_after_ms: i64,
        excluded_request_ids: &'call BTreeSet<RequestId>,
    ) -> OutboxFuture<'call, StoreScan<ClaimedBatch>> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .claim_next_batch(
                    mark_ms,
                    limit,
                    now_ms,
                    required_deadline_after_ms,
                    excluded_request_ids,
                )
                .await
        })
    }
    fn end_overdue(&mut self, now: i64) -> OutboxFuture<'_, StoreScan<Vec<EndedWrite>>> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .end_overdue(now)
                .await
        })
    }
    fn end_overdue_orphans<'call>(
        &'call mut self,
        now_ms: i64,
        live_request_ids: &'call BTreeSet<RequestId>,
    ) -> OutboxFuture<'call, StoreScan<Vec<EndedWrite>>> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .end_overdue_orphans(now_ms, live_request_ids)
                .await
        })
    }
    fn record_sender_delivery<'call>(
        &'call mut self,
        caller: &'call Caller,
        notice: &'call StoredSenderOutcome,
        now: i64,
    ) -> OutboxFuture<'call, bool> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .record_sender_delivery(caller, notice, now)
                .await
        })
    }
    fn sender_outcome<'call>(
        &'call mut self,
        caller: &'call Caller,
        request: &'call RequestId,
    ) -> OutboxFuture<'call, Option<StoredSenderOutcome>> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .sender_outcome(caller, request)
                .await
        })
    }
    fn should_notify_sender<'call>(
        &'call mut self,
        caller: &'call Caller,
        request: &'call RequestId,
    ) -> OutboxFuture<'call, bool> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .should_notify_sender(caller, request)
                .await
        })
    }
    fn sent_without_answer(&mut self) -> OutboxFuture<'_, StoreScan<Vec<UnansweredOutboxClaim>>> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .sent_without_answer()
                .await
        })
    }
    #[cfg(test)]
    fn mark_sent<'call>(
        &'call mut self,
        requests: &'call [RequestId],
        now: i64,
    ) -> OutboxFuture<'call, Vec<StoredOutboxWrite>> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .mark_sent(requests, now)
                .await
        })
    }
    fn record_outcome<'call>(
        &'call mut self,
        request: &'call RequestId,
        outcome: &'call OutboxWriteOutcome,
        now: i64,
    ) -> OutboxFuture<'call, ()> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .record_outcome(request, outcome, now)
                .await
        })
    }
    fn return_not_transmitted<'call>(
        &'call mut self,
        request: &'call RequestId,
        now: i64,
    ) -> OutboxFuture<'call, ()> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .return_not_transmitted(request, now)
                .await
        })
    }
    fn record_late_outcome<'call>(
        &'call mut self,
        request: &'call RequestId,
        outcome: &'call OutboxWriteOutcome,
    ) -> OutboxFuture<'call, ()> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .record_late_outcome(request, outcome)
                .await
        })
    }
    fn return_unanswered<'call>(
        &'call mut self,
        requests: &'call [RequestId],
        now: i64,
    ) -> OutboxFuture<'call, StoreScan<Vec<EndedWrite>>> {
        Box::pin(async move {
            MacOutbox::new(&mut *self.store.lock().await)
                .return_unanswered(requests, now)
                .await
        })
    }
}

#[cfg(test)]
#[path = "outbox_storage_contract_test.rs"]
mod contract_tests;
