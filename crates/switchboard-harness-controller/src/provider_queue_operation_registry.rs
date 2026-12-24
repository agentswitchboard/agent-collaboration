//! In-memory operation-show records for prompts accepted by the Router FIFO.

use collaboration_protocol::{
    ConversationBindingIdentity, ConversationOperationQueueState, ConversationOperationSnapshot,
    ObservationTimestamp, OperationId, ProviderBindingIdentity, ProviderOperationEffect,
    ProviderOperationKind, ProviderOperationStage, ProviderReconciliationState, SessionRef,
};
#[cfg(any(test, feature = "test-support"))]
use std::sync::atomic::{AtomicU64, Ordering};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::Notify;

pub struct ProviderQueueOperationRegistry {
    operations: Mutex<HashMap<OperationId, QueuedProviderOperation>>,
    clock: Arc<dyn router_clock::RuntimeClock>,
    #[cfg(any(test, feature = "test-support"))]
    next_sequence: AtomicU64,
    /// Wakes whoever waits on a queued input's outcome (D1 R14).
    changed: Notify,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderQueuedInput {
    pub input_id: session_event_model::InputId,
    pub position: u64,
    pub preview: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ProviderQueueCancellationError {
    #[error("notQueued")]
    NotQueued,
}

#[derive(Clone)]
struct QueuedProviderOperation {
    target: SessionRef,
    binding: ProviderBindingIdentity,
    queued_at_ms: i64,
    state: ConversationOperationQueueState,
    terminal_at_ms: Option<i64>,
    input_id: session_event_model::InputId,
    preview: String,
    #[cfg(any(test, feature = "test-support"))]
    sequence: u64,
    started: bool,
}

impl ProviderQueueOperationRegistry {
    pub(crate) fn new(clock: Arc<dyn router_clock::RuntimeClock>) -> Self {
        Self {
            operations: Mutex::default(),
            clock,
            #[cfg(any(test, feature = "test-support"))]
            next_sequence: AtomicU64::default(),
            changed: Notify::new(),
        }
    }

    fn now_ms(&self) -> i64 {
        self.clock.utc_now().timestamp_millis()
    }

    pub fn record_queued_contents(
        &self,
        operation_id: OperationId,
        target: SessionRef,
        binding: ProviderBindingIdentity,
        input_id: session_event_model::InputId,
        contents: &[session_event_model::PromptContent],
    ) -> ProviderQueuedInput {
        let preview = queued_content_preview(contents);
        self.record_queued_with_preview(operation_id, target, binding, input_id, preview)
    }

    pub(crate) fn record_queued_with_preview(
        &self,
        operation_id: OperationId,
        target: SessionRef,
        binding: ProviderBindingIdentity,
        input_id: session_event_model::InputId,
        preview: String,
    ) -> ProviderQueuedInput {
        let mut operations = self
            .operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let position = operations
            .values()
            .filter(|operation| {
                operation.target == target
                    && !operation.started
                    && operation.state == ConversationOperationQueueState::RouterQueued
            })
            .count()
            .saturating_add(1);
        let queued = ProviderQueuedInput {
            input_id: input_id.clone(),
            position: u64::try_from(position).unwrap_or(u64::MAX),
            preview: preview.clone(),
        };
        operations.insert(
            operation_id,
            QueuedProviderOperation {
                target,
                binding,
                queued_at_ms: self.now_ms(),
                state: ConversationOperationQueueState::RouterQueued,
                terminal_at_ms: None,
                input_id,
                preview,
                #[cfg(any(test, feature = "test-support"))]
                sequence: self.next_sequence.fetch_add(1, Ordering::Relaxed),
                started: false,
            },
        );
        queued
    }

    /// Resolve previews using the owner snapshot's order and waiting membership.
    pub fn list_in_owner_order(
        &self,
        target: &SessionRef,
        waiting: impl Iterator<Item = session_event_model::InputId>,
    ) -> Vec<ProviderQueuedInput> {
        let operations = self
            .operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let payloads: HashMap<_, _> = operations
            .values()
            .filter(|operation| &operation.target == target)
            .map(|operation| (&operation.input_id, &operation.preview))
            .collect();
        waiting
            .enumerate()
            .filter_map(|(position, input_id)| {
                let preview = (*payloads.get(&input_id)?).clone();
                Some(ProviderQueuedInput {
                    input_id,
                    position: u64::try_from(position.saturating_add(1)).unwrap_or(u64::MAX),
                    preview,
                })
            })
            .collect()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn list(&self, target: &SessionRef) -> Vec<ProviderQueuedInput> {
        let operations = self
            .operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut pending = operations
            .values()
            .filter(|operation| {
                &operation.target == target
                    && !operation.started
                    && operation.state == ConversationOperationQueueState::RouterQueued
            })
            .collect::<Vec<_>>();
        pending.sort_by_key(|operation| operation.sequence);
        pending
            .into_iter()
            .enumerate()
            .map(|(index, operation)| ProviderQueuedInput {
                input_id: operation.input_id.clone(),
                position: u64::try_from(index + 1).unwrap_or(u64::MAX),
                preview: operation.preview.clone(),
            })
            .collect()
    }

    /// Cancels a waiting entry; returns its operation ID. An entry already
    /// started can't be cancelled, so a cancel and a dispatch never both win.
    #[cfg(any(test, feature = "test-support"))]
    pub fn cancel(
        &self,
        target: &SessionRef,
        input_id: &session_event_model::InputId,
    ) -> Result<OperationId, ProviderQueueCancellationError> {
        let mut operations = self
            .operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (operation_id, operation) = operations
            .iter_mut()
            .find(|(_, operation)| &operation.target == target && &operation.input_id == input_id)
            .ok_or(ProviderQueueCancellationError::NotQueued)?;
        if operation.started || operation.state != ConversationOperationQueueState::RouterQueued {
            return Err(ProviderQueueCancellationError::NotQueued);
        }
        operation.state = ConversationOperationQueueState::NotSubmitted {
            reason: "queueCancelled".into(),
        };
        operation.terminal_at_ms = Some(self.now_ms());
        // A caller waiting on this input's outcome learns it was not sent now.
        self.changed.notify_waiters();
        Ok(operation_id.clone())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn try_start(&self, operation_id: &OperationId) -> bool {
        let mut operations = self
            .operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(operation) = operations.get_mut(operation_id) else {
            return false;
        };
        if operation.started || operation.state != ConversationOperationQueueState::RouterQueued {
            return false;
        }
        operation.started = true;
        true
    }

    pub(crate) fn mark_not_submitted(&self, operation_id: &OperationId, reason: impl Into<String>) {
        if let Some(operation) = self
            .operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_mut(operation_id)
        {
            operation.state = ConversationOperationQueueState::NotSubmitted {
                reason: reason.into(),
            };
            operation.terminal_at_ms = Some(self.now_ms());
            self.changed.notify_waiters();
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    #[expect(
        clippy::expect_used,
        reason = "A broken test fixture must fail the calling test"
    )]
    pub async fn wait_for_not_submitted(
        &self,
        operation_id: &OperationId,
    ) -> ConversationOperationQueueState {
        loop {
            let changed = self.changed.notified();
            let state = self
                .snapshot(operation_id)
                .expect("queued operation snapshot")
                .expect("queued operation remains inspectable")
                .queue_state;
            if let Some(state @ ConversationOperationQueueState::NotSubmitted { .. }) = state {
                return state;
            }
            changed.await;
        }
    }

    test_visible! {
        pub(crate) fn clear(&self, operation_id: &OperationId) {
            self.operations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(operation_id);
            self.changed.notify_waiters();
        }
    }

    /// The reason a session's queued input was not sent, once it wasn't.
    pub async fn wait_not_sent(
        &self,
        target: &SessionRef,
        input_id: &session_event_model::InputId,
    ) -> String {
        loop {
            let changed = self.changed.notified();
            let reason = self
                .operations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .values()
                .find(|operation| &operation.target == target && &operation.input_id == input_id)
                .and_then(|operation| match &operation.state {
                    ConversationOperationQueueState::NotSubmitted { reason } => {
                        Some(reason.clone())
                    }
                    ConversationOperationQueueState::RouterQueued => None,
                });
            if let Some(reason) = reason {
                return reason;
            }
            changed.await;
        }
    }

    test_visible! {
        pub(crate) fn snapshot(
            &self,
            operation_id: &OperationId,
        ) -> Result<Option<ConversationOperationSnapshot>, &'static str> {
            let operation = self
                .operations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(operation_id)
                .cloned();
            let Some(operation) = operation else {
                return Ok(None);
            };
            let admitted_at = timestamp_from_millis(operation.queued_at_ms)?;
            let terminal_at = operation
                .terminal_at_ms
                .map(timestamp_from_millis)
                .transpose()?;
            Ok(Some(ConversationOperationSnapshot {
                operation_id: operation_id.clone(),
                operation: ProviderOperationKind::ConversationPrompt,
                binding: ConversationBindingIdentity::ExternalProvider {
                    binding: operation.binding,
                },
                target: Some(operation.target),
                stage: if terminal_at.is_some() {
                    ProviderOperationStage::Terminal
                } else {
                    ProviderOperationStage::Admitted
                },
                effect: ProviderOperationEffect::None,
                reconciliation: if terminal_at.is_some() {
                    ProviderReconciliationState::Confirmed
                } else {
                    ProviderReconciliationState::Unresolved
                },
                terminal_stop_reason: None,
                queue_state: Some(operation.state),
                input_id: Some(operation.input_id),
                admitted_at,
                terminal_at,
            }))
        }
    }
}

pub(crate) fn queued_content_preview(contents: &[session_event_model::PromptContent]) -> String {
    contents
        .iter()
        .find_map(|content| match content {
            session_event_model::PromptContent::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .map(sanitized_text_preview)
        .unwrap_or_default()
}

fn sanitized_text_preview(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|character| !character.is_control())
        .take(80)
        .collect()
}

fn timestamp_from_millis(milliseconds: i64) -> Result<ObservationTimestamp, &'static str> {
    let timestamp = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(milliseconds)
        .ok_or("provider queue timestamp is outside the supported range")?
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    ObservationTimestamp::try_from(timestamp)
        .map_err(|_| "provider queue timestamp is outside the supported range")
}

#[cfg(any(test, feature = "test-support"))]
impl Default for ProviderQueueOperationRegistry {
    fn default() -> Self {
        Self::new(Arc::new(router_clock::ManualClock::new(
            chrono::DateTime::UNIX_EPOCH,
        )))
    }
}

#[cfg(test)]
#[path = "provider_queue_operation_registry_test.rs"]
mod tests;
