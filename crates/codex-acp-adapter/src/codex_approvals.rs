//! One reader per native turn. Admission and the end of a wait use the same outer lock.
//! Custody can submit synchronously during either operation using only its reply slots.
mod reply_slots;
use crate::permission_translation::FileChange;
use collaboration_protocol::{CodexGeneration, EndpointRef, SessionRef, UuidIdentity};
pub use reply_slots::{CodexApprovalHarness, NativeReply};
use reply_slots::{ReplySlot, RequestId};
use router_clock::RuntimeClock;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha512};
use std::{
    collections::HashMap,
    num::NonZeroU64,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};
use switchboard_approval_ports::{
    ApprovalCustodyPort, ApprovalScope, ApprovalToolCallId, ApprovalTurnId, MacWaitCause,
    WaitingRequestId,
};
use tokio::sync::mpsc;
use uuid::{Timestamp, Uuid};

#[derive(Clone, Debug, Hash, Eq, PartialEq)]
pub(crate) struct TurnKey {
    epoch: UuidIdentity,
    generation: u64,
    pub thread: String,
    pub turn: String,
}

impl TurnKey {
    pub(crate) fn new(generation: &CodexGeneration, thread: &str, turn: &str) -> Self {
        Self {
            epoch: generation.service_epoch.clone(),
            generation: generation.generation.into(),
            thread: thread.to_owned(),
            turn: turn.to_owned(),
        }
    }
}

type BindRun = Arc<dyn Fn(&SessionRef, String, NonZeroU64) + Send + Sync>;
type RetireRun = Arc<dyn Fn(&SessionRef, &str, NonZeroU64) + Send + Sync>;

#[derive(Clone)]
pub struct CodexApprovalAttachment {
    harness: Arc<CodexApprovalHarness>,
    custody: Arc<dyn ApprovalCustodyPort + Send + Sync>,
    clock: Arc<dyn RuntimeClock>,
    bind: BindRun,
    retire: RetireRun,
}

impl CodexApprovalAttachment {
    pub fn new(
        harness: Arc<CodexApprovalHarness>,
        custody: Arc<dyn ApprovalCustodyPort + Send + Sync>,
        clock: Arc<dyn RuntimeClock>,
        bind: impl Fn(&SessionRef, String, NonZeroU64) + Send + Sync + 'static,
        retire: impl Fn(&SessionRef, &str, NonZeroU64) + Send + Sync + 'static,
    ) -> Self {
        Self {
            harness,
            custody,
            clock,
            bind: Arc::new(bind),
            retire: Arc::new(retire),
        }
    }

    fn nonce(&self) -> Option<workspace_ids::RequestId> {
        let now = self.clock.utc_now();
        let timestamp = Timestamp::from_unix(
            uuid::NoContext,
            u64::try_from(now.timestamp()).ok()?,
            now.timestamp_subsec_nanos(),
        );
        Uuid::new_v7(timestamp).to_string().parse().ok()
    }

    fn end_wait(&self, wait: WaitingRequestId, cause: MacWaitCause) {
        self.custody
            .wait_ended(self.harness.values.wait_ended(wait, cause));
    }
}

#[derive(Clone, Default)]
pub struct CodexApprovals(Arc<Registry>);

type SupervisorOwned = Arc<dyn Fn(&str) -> bool + Send + Sync>;

#[derive(Default)]
struct Registry {
    supervisor_owned: OnceLock<SupervisorOwned>,
    generation: AtomicU64,
    attachment: OnceLock<(EndpointRef, CodexApprovalAttachment)>,
    readers: Mutex<HashMap<TurnKey, Reader>>,
}

enum Reader {
    Live {
        run: NonZeroU64,
        // Even after hand-over, replay on either connection must not ask again.
        seen: HashMap<RequestId, ([u8; 64], WaitingRequestId)>,
    },
    Orphaned,
    Draining,
}

impl CodexApprovals {
    /// Called as the generation gate opens. A stale connection must not resurrect a marker.
    pub fn generation_started(&self, generation: &CodexGeneration) {
        let mut readers = self.readers();
        let current = u64::from(generation.generation);
        self.0.generation.fetch_max(current, Ordering::Relaxed);
        readers.retain(|key, reader| {
            !matches!(reader, Reader::Orphaned)
                || (key.epoch == generation.service_epoch && key.generation >= current)
        });
    }

    pub fn attach(
        &self,
        endpoint: EndpointRef,
        attachment: CodexApprovalAttachment,
    ) -> Result<(), &'static str> {
        self.0
            .attachment
            .set((endpoint, attachment))
            .map_err(|_| "Codex approval custody already attached")
    }

    fn readers(&self) -> MutexGuard<'_, HashMap<TurnKey, Reader>> {
        self.0
            .readers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn set_supervisor_owned_guard(&self, guard: SupervisorOwned) -> Result<(), &'static str> {
        self.0
            .supervisor_owned
            .set(guard)
            .map_err(|_| "Codex supervisor ownership already attached")
    }

    pub fn has_live_turn(&self, thread: &str, turn: &str) -> bool {
        self.readers().iter().any(|(key, reader)| {
            key.thread == thread && key.turn == turn && matches!(reader, Reader::Live { .. })
        })
    }

    pub fn accept_turn(
        &self,
        generation: &CodexGeneration,
        thread: &str,
        turn: &str,
    ) -> Option<CodexTurn> {
        static NEXT_RUN: AtomicU64 = AtomicU64::new(1);
        let key = TurnKey::new(generation, thread, turn);
        let mut readers = self.readers();
        if readers.contains_key(&key)
            || self
                .0
                .supervisor_owned
                .get()
                .is_some_and(|owns| owns(thread))
        {
            return None;
        }
        let run = NonZeroU64::new(NEXT_RUN.fetch_add(1, Ordering::Relaxed))?;
        let bound = self.0.attachment.get().and_then(|(endpoint, attachment)| {
            let session = SessionRef {
                endpoint: endpoint.clone(),
                session_id: thread.to_owned().try_into().ok()?,
            };
            let Ok(turn_id) = ApprovalTurnId::parse(turn) else {
                tracing::warn!(
                    thread_id = thread,
                    turn_id = turn,
                    "invalid Codex approval turn id"
                );
                return None;
            };
            (attachment.bind)(&session, thread.to_owned(), run);
            let Some(binding) = attachment.harness.binding(thread) else {
                (attachment.retire)(&session, thread, run);
                return None;
            };
            Some(BoundTurn {
                session,
                scope: ApprovalScope::from_admitted_turn(binding, run, turn_id),
                attachment: attachment.clone(),
            })
        });
        readers.insert(
            key.clone(),
            Reader::Live {
                run,
                seen: HashMap::new(),
            },
        );
        let (sender, replies) = mpsc::unbounded_channel();
        Some(CodexTurn {
            registry: self.clone(),
            key,
            run,
            bound,
            sender,
            replies,
            file_changes: HashMap::new(),
        })
    }

    /// A second observer can recognize a wait but never receives the original writer.
    pub fn replay(&self, generation: &CodexGeneration, callback: &Value) -> CodexAdmission {
        let Some(request) = NativeRequest::parse(callback) else {
            return CodexAdmission::Unrelated;
        };
        let key = TurnKey::new(generation, request.thread, request.turn);
        let digest = request.digest();
        let readers = self.readers();
        let Some(Reader::Live { seen, .. }) = readers.get(&key) else {
            return CodexAdmission::Unrelated;
        };
        seen.get(&request.id)
            .map_or(CodexAdmission::Unrelated, |previous| {
                request.replay(previous, &digest)
            })
    }

    pub(crate) fn claim_drain(&self, key: &TurnKey) -> bool {
        let mut readers = self.readers();
        if !matches!(readers.get(key), Some(Reader::Orphaned)) {
            return false;
        }
        readers.insert(key.clone(), Reader::Draining);
        true
    }

    pub(crate) fn finish_drain(&self, key: &TurnKey, lost: bool) {
        let mut readers = self.readers();
        if matches!(readers.get(key), Some(Reader::Draining)) {
            if lost && key.generation >= self.0.generation.load(Ordering::Relaxed) {
                readers.insert(key.clone(), Reader::Orphaned);
            } else {
                readers.remove(key);
            }
        }
    }
}

struct BoundTurn {
    session: SessionRef,
    scope: ApprovalScope,
    attachment: CodexApprovalAttachment,
}

pub struct CodexTurn {
    registry: CodexApprovals,
    key: TurnKey,
    run: NonZeroU64,
    bound: Option<BoundTurn>,
    sender: mpsc::UnboundedSender<NativeReply>,
    replies: mpsc::UnboundedReceiver<NativeReply>,
    file_changes: HashMap<String, Vec<FileChange>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CodexAdmission {
    Waiting(WaitingRequestId),
    Replay(WaitingRequestId),
    Denied(&'static str),
    Unrelated,
}

pub(crate) fn managed_method(method: &str) -> bool {
    matches!(
        method,
        "item/commandExecution/requestApproval"
            | "item/fileChange/requestApproval"
            | "item/permissions/requestApproval"
            | "item/tool/requestUserInput"
            | "mcpServer/elicitation/request"
    )
}

struct NativeRequest<'a> {
    method: &'a str,
    params: &'a Value,
    thread: &'a str,
    turn: &'a str,
    raw_id: &'a Value,
    id: RequestId,
}

impl<'a> NativeRequest<'a> {
    fn parse(callback: &'a Value) -> Option<Self> {
        let method = callback.get("method")?.as_str()?;
        let params = callback.get("params")?;
        if !managed_method(method) {
            return None;
        }
        let raw_id = callback.get("id")?;
        Some(Self {
            method,
            params,
            raw_id,
            id: RequestId::parse(raw_id)?,

            thread: params.get("threadId")?.as_str()?,
            turn: params.get("turnId")?.as_str()?,
        })
    }

    fn digest(&self) -> [u8; 64] {
        let mut contents = json!([self.method, self.params]);
        contents.sort_all_objects();
        Sha512::digest(contents.to_string().as_bytes()).into()
    }

    fn replay(
        &self,
        (digest, wait): &([u8; 64], WaitingRequestId),
        incoming: &[u8; 64],
    ) -> CodexAdmission {
        if digest == incoming {
            CodexAdmission::Replay(wait.clone())
        } else {
            self.deny("Codex request content changed")
        }
    }

    fn deny(&self, reason: &'static str) -> CodexAdmission {
        crate::NativeRefusalLog::from_callback(self.method, self.params).warn_before_reply(
            self.raw_id,
            reason,
            false,
        );
        CodexAdmission::Denied(reason)
    }
}

impl CodexTurn {
    /// File approvals carry only an item ID. Keep its preview local to this live turn.
    pub fn observe_file_change(&mut self, message: &Value) {
        let Some(method @ ("item/started" | "item/completed")) =
            message.get("method").and_then(Value::as_str)
        else {
            return;
        };
        if message.pointer("/params/threadId").and_then(Value::as_str) != Some(&self.key.thread)
            || message.pointer("/params/turnId").and_then(Value::as_str) != Some(&self.key.turn)
            || message.pointer("/params/item/type").and_then(Value::as_str) != Some("fileChange")
        {
            return;
        }
        let Some(id) = message.pointer("/params/item/id").and_then(Value::as_str) else {
            return;
        };
        self.file_changes.remove(id);
        if method == "item/started"
            && let Some(changes) = message.pointer("/params/item/changes")
            && let Ok(files) = Vec::<FileChange>::deserialize(changes)
        {
            self.file_changes.insert(id.to_owned(), files);
        }
    }

    pub async fn next_reply(&mut self) -> Option<NativeReply> {
        self.replies.recv().await
    }

    #[must_use]
    pub fn admit(&mut self, callback: &Value) -> CodexAdmission {
        let Some(request) = NativeRequest::parse(callback) else {
            return CodexAdmission::Unrelated;
        };
        if request.thread != self.key.thread || request.turn != self.key.turn {
            return CodexAdmission::Unrelated;
        }
        // A large patch must not block other turns' admissions or cancellations.
        let changes = request
            .params
            .get("itemId")
            .and_then(Value::as_str)
            .and_then(|id| self.file_changes.get(id))
            .map(Vec::as_slice)
            .unwrap_or_default();
        let translation =
            crate::permission_translation::translate(request.method, request.params, changes);
        let digest = request.digest();
        let mut order = self.registry.readers();
        let Some(Reader::Live { run, seen }) = order.get_mut(&self.key) else {
            return request.deny("Approval turn has stopped");
        };
        if *run != self.run {
            return request.deny("Approval turn has stopped");
        }

        if let Some(previous) = seen.get(&request.id) {
            return request.replay(previous, &digest);
        }
        let table = match translation {
            Ok(table) => table,
            Err(reason) => return request.deny(reason),
        };
        let Some(bound) = &self.bound else {
            return request.deny("Approval turn is not bound");
        };
        let bridge = &bound.attachment;
        let Some(nonce) = bridge.nonce() else {
            return request.deny("Approval request identity unavailable");
        };
        let NativeRequest {
            id, params, method, ..
        } = request;
        let values = &bridge.harness.values;
        let ask = match params
            .get("itemId")
            .and_then(Value::as_str)
            .and_then(ApprovalToolCallId::from_agent)
        {
            Some(item) => values.admitted_tool_ask(bound.scope.clone(), nonce, table.offer, item),
            None => values.admitted_ask(bound.scope.clone(), nonce, table.offer),
        };
        let wait = ask.waiting_request().clone();
        seen.insert(id.clone(), (digest, wait.clone()));
        bridge.harness.slots().insert(
            wait.clone(),
            ReplySlot {
                turn: self.key.clone(),
                id,
                digest,
                encode: table.encode,
                log: crate::NativeRefusalLog::from_callback(method, params),
                sender: self.sender.clone(),
                revoked: false,
            },
        );
        bridge.custody.admit_ask(ask);
        CodexAdmission::Waiting(wait)
    }

    /// Both writers use this path. Resolution never creates a new ask or an outgoing response.
    pub fn handle_callback(&mut self, message: &Value) -> Option<NativeReply> {
        // Not ours without our thread: Codex asks every client to refresh a sign-in, and the first
        // answer, also an error, ends it. The person's own Codex answers.
        if message.pointer("/params/threadId").and_then(Value::as_str)
            != Some(self.key.thread.as_str())
        {
            return None;
        }
        if message.get("method").and_then(Value::as_str) == Some("serverRequest/resolved") {
            if let Some(id) = message.pointer("/params/requestId") {
                self.resolved(id);
            }
            return None;
        }
        let id = message.get("id").filter(|id| !id.is_null())?;
        let method = message.get("method")?.as_str()?;
        let params = message.get("params")?;
        if !managed_method(method) || params.get("turnId").is_none_or(Value::is_null) {
            let reason = if managed_method(method) {
                "Approval request has no turn"
            } else {
                "Unsupported Codex request"
            };
            crate::NativeRefusalLog::from_callback(method, params)
                .warn_before_reply(id, reason, false);
            return Some(NativeReply {
                id: id.clone(),
                result: Err(reason),
            });
        }
        match self.admit(message) {
            CodexAdmission::Denied(reason) => Some(NativeReply {
                id: id.clone(),
                result: Err(reason),
            }),
            CodexAdmission::Waiting(_) | CodexAdmission::Replay(_) | CodexAdmission::Unrelated => {
                None
            }
        }
    }

    pub async fn flush_replies(
        &mut self,
        connection: &mut codex_native_integration::NativeProtocolConnection,
    ) -> Result<(), codex_native_integration::NativeConnectionError> {
        while let Some(reply) = self.try_reply() {
            reply.write(connection).await?;
        }
        Ok(())
    }

    pub fn try_reply(&mut self) -> Option<NativeReply> {
        self.replies.try_recv().ok()
    }

    pub fn completed(&mut self) {
        self.finish(MacWaitCause::AgentAskWithdrawn);
    }

    pub fn resolved(&self, id: &Value) {
        let order = self.registry.readers();
        if let Some(Reader::Live { run, seen }) = order.get(&self.key)
            && *run == self.run
            && let Some(bound) = &self.bound
            && let Some(id) = RequestId::parse(id)
            && let Some((_, wait)) = seen.get(&id)
            && bound.attachment.harness.owns_wait(wait)
        {
            bound
                .attachment
                .end_wait(wait.clone(), MacWaitCause::AgentAskWithdrawn);
        }
    }

    pub fn stop(&mut self) {
        self.finish(MacWaitCause::TurnStopRequested);
    }
    pub fn connection_lost(&mut self) {
        self.finish(MacWaitCause::AgentConnectionLost);
    }

    /// The stop did not reach Codex, so the turn can go on there and the next load answers what it
    /// asks. An older generation, or a reader that came since, stays.
    pub(crate) fn stop_did_not_arrive(&self) {
        let mut readers = self.registry.readers();
        if self.key.generation >= self.registry.0.generation.load(Ordering::Relaxed) {
            readers.entry(self.key.clone()).or_insert(Reader::Orphaned);
        }
    }

    fn finish(&mut self, cause: MacWaitCause) {
        self.file_changes.clear();
        let mut readers = self.registry.readers();
        let Some(Reader::Live { run, seen }) = readers.get(&self.key) else {
            return;
        };
        if *run != self.run {
            return;
        }
        if let Some(bound) = self.bound.take() {
            let bridge = &bound.attachment;
            for (id, (digest, wait)) in seen {
                let waiting = bridge.harness.slots().get(wait).is_some_and(|slot| {
                    !slot.revoked
                        && slot.turn == self.key
                        && slot.id == *id
                        && slot.digest == *digest
                });
                if waiting {
                    bridge.end_wait(wait.clone(), cause);
                }
            }
            (bridge.retire)(&bound.session, &self.key.thread, self.run);
        }
        if cause == MacWaitCause::AgentConnectionLost
            && self.key.generation >= self.registry.0.generation.load(Ordering::Relaxed)
        {
            readers.insert(self.key.clone(), Reader::Orphaned);
        } else {
            readers.remove(&self.key);
        }
    }
}

impl Drop for CodexTurn {
    fn drop(&mut self) {
        self.finish(MacWaitCause::AgentAskWithdrawn);
    }
}

#[cfg(test)]
#[path = "codex_approvals_test.rs"]
mod tests;
