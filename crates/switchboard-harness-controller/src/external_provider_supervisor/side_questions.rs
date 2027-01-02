//! In-memory idempotency and admission, independent of the parent's turn queue.
use super::{ExternalProviderSupervisor, HarnessConnection, harness_connection::ForkCustodyHook};
use collaboration_protocol::{EndpointRef, SessionRef};
use provider_session_machines::session_lifecycle_machine::SessionLifecycle;
use router_clock::{ClockInstant, RuntimeClock};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex, OnceLock, PoisonError},
    time::Duration,
};
use switchboard_harness_contracts::{ForkOpening, HarnessSessionId, OpenAccess, OpenSetup};
use switchboard_session_payloads::side_question::{
    SideQuestionAction as Action, SideQuestionFailureReason as Failure,
    SideQuestionRefusalReason as Refusal, SideQuestionReply as Reply,
};
use switchboard_session_store_contracts::SessionStore;
use tokio::sync::watch;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use workspace_ids::RequestId;

pub const SIDE_QUESTION_TIMEOUT: Duration = Duration::from_secs(60);
pub const MAX_CONCURRENT_SIDE_QUESTIONS_PER_CHAT: usize = 2;
const RETAINED: usize = 256;
const UNKNOWN: Reply = Reply::Failed {
    reason: Failure::EndedUnknown,
};
const UNLOADED: Reply = Reply::Refused {
    reason: Refusal::ChatNotLoaded,
};

// SessionRef is the parsed service/endpoint/session log key.
type Key = (SessionRef, RequestId);
#[derive(Default, Clone)]
pub(crate) struct Questions(Arc<Mutex<Registry>>);
#[derive(Default)]
struct Registry {
    live_forks: HashSet<(EndpointRef, String)>,
    active: HashMap<Key, (CancellationToken, watch::Receiver<Option<Reply>>)>,
    settled: VecDeque<(Key, Reply)>,
}

// A new account door may attach while another door is answering a question.
// Keep its child out of recovery even after the caller's slot is released.
struct LiveFork {
    questions: Questions,
    key: (EndpointRef, String),
}

impl Drop for LiveFork {
    fn drop(&mut self) {
        self.questions
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .live_forks
            .remove(&self.key);
    }
}

async fn clear_deleted(store: &dyn SessionStore, endpoint: &EndpointRef, child: &str) -> bool {
    if store
        .lock()
        .await
        .clear_ephemeral_fork(endpoint, child)
        .await
        .is_err()
    {
        tracing::warn!("could not clear ephemeral fork custody");
        return false;
    }
    true
}

impl Questions {
    fn custody_hooks(
        &self,
        store: Arc<dyn SessionStore>,
        clock: Arc<dyn RuntimeClock>,
        endpoint: EndpointRef,
        request: RequestId,
    ) -> (ForkCustodyHook, ForkCustodyHook) {
        let questions = self.clone();
        let lease = Arc::new(OnceLock::new());
        let retain = lease.clone();
        let owner = endpoint.clone();
        let writer = store.clone();
        let on_forked: ForkCustodyHook = Box::new(move |child| {
            Box::pin(async move {
                let key = (owner.clone(), child.clone());
                if !questions
                    .0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .live_forks
                    .insert(key.clone())
                {
                    return false;
                }
                let _ = retain.set(LiveFork { questions, key });
                let now = clock.utc_now().timestamp_millis();
                if writer
                    .lock()
                    .await
                    .record_ephemeral_fork(&owner, &child, request.as_str(), now)
                    .await
                    .is_err()
                {
                    tracing::warn!("could not record ephemeral fork custody");
                    return false;
                }
                true
            })
        });
        let on_deleted: ForkCustodyHook = Box::new(move |child| {
            Box::pin(async move {
                let _lease = lease;
                clear_deleted(store.as_ref(), &endpoint, &child).await
            })
        });
        (on_forked, on_deleted)
    }

    pub(super) fn recover_on_attach(
        &self,
        tasks: &TaskTracker,
        store: Arc<dyn SessionStore>,
        door: &super::RuntimeBinding,
    ) {
        let endpoint = door.identity.endpoint.clone();
        let connection = door.connection.clone();
        let retirement = door.retirement.clone();
        let questions = self.clone();
        tasks.spawn(async move {
            tokio::select! {
                biased;
                () = retirement.cancelled() => {},
                () = questions.drain_pending(store.as_ref(), &endpoint, connection.as_ref()) => {},
            }
        });
    }

    async fn drain_pending(
        &self,
        store: &dyn SessionStore,
        endpoint: &EndpointRef,
        connection: &dyn HarnessConnection,
    ) {
        let Ok(pending) = store.lock().await.pending_ephemeral_forks(endpoint).await else {
            tracing::warn!("could not read pending ephemeral forks");
            return;
        };
        // Release the store before RPCs. A stalled delete must not block other children.
        futures_util::stream::StreamExt::for_each_concurrent(
            futures_util::stream::iter(pending),
            8,
            |child| async move {
                let key = (endpoint.clone(), child);
                if !self
                    .0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .live_forks
                    .insert(key.clone())
                {
                    return;
                }
                let lease = LiveFork {
                    questions: self.clone(),
                    key,
                };
                if connection.delete_ephemeral_fork(lease.key.1.clone()).await {
                    clear_deleted(store, endpoint, &lease.key.1).await;
                }
            },
        )
        .await;
    }

    async fn handle<F, Fut>(
        &self,
        tasks: &TaskTracker,
        clock: Arc<dyn RuntimeClock>,
        key: Key,
        action: Action,
        start: F,
    ) -> Reply
    where
        F: FnOnce(String, CancellationToken, ClockInstant) -> Fut + Send + 'static,
        Fut: Future<Output = Reply> + Send + 'static,
    {
        let mut receiver = {
            let mut registry = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((_, answer)) = registry.settled.iter().find(|(k, _)| k == &key) {
                return answer.clone();
            }
            if let Some((cancel, receiver)) = registry.active.get(&key) {
                match action {
                    Action::Status => return Reply::Running,
                    Action::Cancel => cancel.cancel(),
                    Action::Ask(_) => {}
                }
                receiver.clone()
            } else {
                let Action::Ask(text) = action else {
                    return UNKNOWN;
                };
                if registry
                    .active
                    .keys()
                    .filter(|(session, _)| session == &key.0)
                    .count()
                    >= MAX_CONCURRENT_SIDE_QUESTIONS_PER_CHAT
                {
                    return Reply::Refused {
                        reason: Refusal::Busy,
                    };
                }
                let cancel = CancellationToken::new();
                let (sender, receiver) = watch::channel(None);
                registry
                    .active
                    .insert(key.clone(), (cancel.clone(), receiver.clone()));
                let questions = self.clone();
                let deadline = clock.monotonic_now().after(SIDE_QUESTION_TIMEOUT);
                tasks.spawn(async move {
                    let answer = tokio::select! {
                        biased;
                        () = cancel.cancelled() => Reply::Failed { reason: Failure::Cancelled },
                        () = clock.sleep_until(deadline) => {
                            cancel.cancel();
                            Reply::Failed { reason: Failure::TimedOut }
                        }
                        answer = start(text, cancel.clone(), deadline) => answer,
                    };
                    let mut state = questions.0.lock().unwrap_or_else(PoisonError::into_inner);
                    state.active.remove(&key);
                    if state.settled.len() >= RETAINED {
                        state.settled.pop_front();
                    }
                    state.settled.push_back((key, answer.clone()));
                    sender.send_replace(Some(answer));
                });
                receiver
            }
        };
        let _ = receiver.changed().await;
        receiver.borrow().clone().unwrap_or(UNKNOWN)
    }
}

impl ExternalProviderSupervisor {
    pub async fn side_question(&self, target: SessionRef, id: RequestId, action: Action) -> Reply {
        let owner = self.clone();
        self.inner
            .side_questions
            .handle(
                &self.inner.operation_tasks,
                self.clock(),
                (target.clone(), id.clone()),
                action,
                move |question, cancel, deadline| async move {
                    owner.ask_once(target, id, question, cancel, deadline).await
                },
            )
            .await
    }
    async fn ask_once(
        &self,
        target: SessionRef,
        id: RequestId,
        question: String,
        cancel: CancellationToken,
        deadline: ClockInstant,
    ) -> Reply {
        if !self
            .owner_session_snapshot(&target)
            .is_some_and(|s| matches!(s.lifecycle, SessionLifecycle::Live { .. }))
        {
            return UNLOADED;
        }
        let Some(runtime) = self
            .inner
            .for_session(&target)
            .filter(|r| !r.retirement.is_cancelled())
        else {
            return UNLOADED;
        };
        let Ok(Some(record)) = self.inner.store.lock().await.session_record(&target).await else {
            return UNLOADED;
        };
        if record.desired_state != switchboard_session_store_contracts::SessionDesiredState::Open {
            return UNLOADED;
        }
        let opening = ForkOpening {
            parent: HarnessSessionId(String::from(
                record
                    .resume
                    .provider_resume_session_id
                    .unwrap_or(target.session_id),
            )),
            cut_message_id: None,
            mode: "plan".into(),
            setup: OpenSetup {
                cwd: String::from(record.working_directory).into(),
                requested_access: Some(OpenAccess::WriteRestricted),
                work_roots: Default::default(),
                scratch_folder: None,
                mcp_session_auth: None,
            },
        };
        let (on_forked, on_deleted) = self.inner.side_questions.custody_hooks(
            self.inner.store.clone(),
            self.clock(),
            target.endpoint,
            id,
        );
        let remaining = deadline.saturating_duration_since(self.inner.clock.monotonic_now());
        runtime
            .connection
            .run_ephemeral_side_question(
                opening, question, remaining, cancel, on_forked, on_deleted,
            )
            .await
    }
}

#[cfg(test)]
#[path = "side_questions_test.rs"]
mod tests;
