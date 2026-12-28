//! Owns pending calls and completion tasks for each physical socket.
use super::workspace_link_text::write_central_text;
use super::workspace_socket_attachment::{SocketAttachment, socket_open, socket_tag};
use crate::worker_clock::WorkspaceClock;
use central_link_protocol::{
    CorrelationId, DataFrame, EgressReader, FreshCorrelationId, LinkFrame, MacCall, MacCallAddress,
    MacCallReply, TypedCallCorrelations, TypedCallResult, encode_central_egress,
};
use fleet_rpc::CallFailure;
use fleet_runtime_ports::{Clock, SyncTime};
use futures_channel::oneshot;
use futures_util::future::select;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
};
use worker::{State, WebSocket};

type LinkReply = TypedCallResult<MacCallReply>;

pub(super) enum BeginMacCallError {
    CapacityFull,
    Failed(CallFailure),
}

impl BeginMacCallError {
    fn into_call_failure(self) -> CallFailure {
        match self {
            Self::CapacityFull => CallFailure::NeverReached,
            Self::Failed(failure) => failure,
        }
    }
}

pub(super) struct WrittenMacCall<'a> {
    pub(super) pending: PendingAttempt<'a>,
    pub(super) answer: oneshot::Receiver<LinkReply>,
}

impl WrittenMacCall<'_> {
    pub(super) async fn wait_for_authorized_reply(
        mut self,
        clock: &WorkspaceClock,
    ) -> Result<LinkReply, CallFailure> {
        use futures_util::future::Either;
        let timeout = clock.wait_for_mac_call(self.pending.deadline);
        match select(&mut self.pending.arrived, std::pin::pin!(timeout)).await {
            Either::Left((Ok(()), _)) => self.answer.await.map_err(|_| CallFailure::AnswerLost),
            _ => Err(CallFailure::AnswerLost),
        }
    }
}

struct Waiter {
    arrived: oneshot::Sender<()>,
    address: MacCallAddress,
    deadline: SyncTime,
    answer: oneshot::Sender<LinkReply>,
}

type SocketWaiters = BTreeMap<String, TypedCallCorrelations<Waiter>>;

type SocketCompletions = BTreeMap<String, Vec<oneshot::Sender<()>>>;

#[derive(Clone, Default)]
pub(super) struct PendingMacCalls {
    waiters: Arc<Mutex<SocketWaiters>>,
    awake: Arc<Mutex<std::collections::BTreeSet<String>>>,
    rounds: Arc<
        Mutex<
            BTreeMap<String, std::sync::Weak<central_link_call_composition::SocketApprovalRounds>>,
        >,
    >,
    completions: Arc<Mutex<SocketCompletions>>,
    #[cfg(feature = "test-support")]
    approval_before_write: Arc<Mutex<Option<oneshot::Sender<()>>>>,
}

impl PendingMacCalls {
    pub(super) fn first_frame(&self, tag: String) -> bool {
        self.awake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(tag)
    }

    pub(super) fn rounds_for(
        &self,
        tag: String,
    ) -> Arc<central_link_call_composition::SocketApprovalRounds> {
        let mut active = self.rounds.lock().unwrap_or_else(PoisonError::into_inner);
        active.retain(|_, owner| owner.strong_count() != 0);
        if let Some(owner) = active.get(&tag).and_then(std::sync::Weak::upgrade) {
            return owner;
        }
        let owner = Arc::new(central_link_call_composition::SocketApprovalRounds::default());
        active.insert(tag, Arc::downgrade(&owner));
        owner
    }

    pub(super) fn is_at_capacity(&self, socket_tag: &str) -> bool {
        self.lock()
            .get(socket_tag)
            .is_some_and(TypedCallCorrelations::is_full)
    }

    pub(super) fn begin_mac_call(
        &self,
        clock: &WorkspaceClock,
        socket: &WebSocket,
        socket_tag: String,
        request: Box<MacCall>,
        address: MacCallAddress,
        deadline: SyncTime,
    ) -> Result<WrittenMacCall<'_>, CallFailure> {
        self.begin_approval_mac_call(clock, socket, socket_tag, request, address, deadline)
            .map_err(BeginMacCallError::into_call_failure)
    }

    pub(super) fn begin_approval_mac_call(
        &self,
        clock: &WorkspaceClock,
        socket: &WebSocket,
        socket_tag: String,
        request: Box<MacCall>,
        address: MacCallAddress,
        deadline: SyncTime,
    ) -> Result<WrittenMacCall<'_>, BeginMacCallError> {
        if !socket_open(socket) || clock.now() >= deadline {
            return Err(BeginMacCallError::Failed(CallFailure::NeverReached));
        }
        let attachment = SocketAttachment::read(socket)
            .map_err(|_| BeginMacCallError::Failed(CallFailure::NeverReached))?
            .ok_or(BeginMacCallError::Failed(CallFailure::NeverReached))?;
        attachment
            .mac_calls
            .check_request(&request)
            .map_err(|_| BeginMacCallError::Failed(CallFailure::NeverReached))?;
        let correlation = FreshCorrelationId::mint_at(clock.now().unix_millis());
        let frame = LinkFrame::Data(DataFrame::CallMac {
            correlation_id: correlation.wire_id().clone(),
            request,
        });
        let encoded = encode_central_egress(&frame, EgressReader::Mac(attachment.mac_vocabulary))
            .map_err(|error| {
            BeginMacCallError::Failed(match error {
                central_link_protocol::ProtocolError::VocabularyTooOld { .. } => {
                    CallFailure::VocabularyTooOld
                }
                _ => CallFailure::NeverReached,
            })
        })?;
        let written = self.register(socket_tag, correlation, address, deadline)?;
        if clock.now() >= deadline {
            return Err(BeginMacCallError::Failed(CallFailure::NeverReached));
        }
        write_central_text(socket, encoded)
            .map_err(|_| BeginMacCallError::Failed(CallFailure::AnswerLost))?;
        Ok(written)
    }

    fn register(
        &self,
        socket_tag: String,
        correlation: FreshCorrelationId,
        address: MacCallAddress,
        deadline: SyncTime,
    ) -> Result<WrittenMacCall<'_>, BeginMacCallError> {
        let (answer, receiver) = oneshot::channel();
        let (arrived, arrival) = oneshot::channel();
        let correlation_id = correlation.wire_id().clone();
        let mut guard = self.lock();
        let waiters = guard.entry(socket_tag.clone()).or_default();
        if waiters.is_full() {
            return Err(BeginMacCallError::CapacityFull);
        }
        waiters
            .register(
                correlation,
                Waiter {
                    arrived,
                    address,
                    deadline,
                    answer,
                },
            )
            .map_err(|_| BeginMacCallError::Failed(CallFailure::NeverReached))?;
        drop(guard);
        Ok(WrittenMacCall {
            pending: PendingAttempt {
                arrived: arrival,
                deadline,
                calls: self,
                socket_tag,
                correlation_id,
            },
            answer: receiver,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, SocketWaiters> {
        self.waiters.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn retire(&self, socket_tag: &str, correlation_id: &CorrelationId) -> Option<Waiter> {
        self.lock().get_mut(socket_tag)?.retire(correlation_id)
    }

    pub(super) fn take_reply(
        &self,
        state: &State,
        socket: &WebSocket,
        correlation_id: &CorrelationId,
        result: &LinkReply,
        now: SyncTime,
    ) -> Option<oneshot::Sender<LinkReply>> {
        let waiter = socket_tag(state, socket).and_then(|tag| {
            self.lock()
                .get_mut(&tag)?
                .take_if(correlation_id, |waiter| {
                    now < waiter.deadline && waiter.address.matches_reply(result)
                })
        })?;
        let _ = waiter.arrived.send(());
        Some(waiter.answer)
    }

    pub(in super::super) fn run_socket_completion(
        &self,
        state: &State,
        socket: &WebSocket,
        completion: collaboration_central_core::LinkCallCompletion,
    ) {
        let Some(tag) = socket_tag(state, socket) else {
            return;
        };
        let stopped = self.socket_ended(tag);
        state.wait_until(async move {
            let _ = select(stopped, completion).await;
        });
    }

    pub(super) fn socket_ended(&self, tag: String) -> oneshot::Receiver<()> {
        let (stop, stopped) = oneshot::channel();
        let mut completions = self
            .completions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let tasks = completions.entry(tag).or_default();
        tasks.retain(|task| !task.is_canceled());
        tasks.push(stop);
        stopped
    }

    #[cfg(feature = "test-support")]
    pub(super) fn approval_before_write(&self) -> Option<oneshot::Receiver<()>> {
        let (cancel, canceled) = oneshot::channel();
        let mut current = self
            .approval_before_write
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if current.as_ref().is_some_and(|cancel| !cancel.is_canceled()) {
            return None;
        }
        *current = Some(cancel);
        Some(canceled)
    }

    #[cfg(feature = "test-support")]
    pub(in super::super) fn drop_approval_before_write(&self) -> bool {
        self.approval_before_write
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .is_some_and(|cancel| cancel.send(()).is_ok())
    }

    pub(in super::super) fn close(
        &self,
        state: &State,
        socket: &WebSocket,
        code: u16,
        reason: Option<&str>,
    ) -> worker::Result<()> {
        if let Some(socket_tag) = socket_tag(state, socket) {
            self.awake
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&socket_tag);
            self.lock().remove(&socket_tag);
            self.completions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&socket_tag);
        }
        socket.close(Some(code), reason)
    }

    #[cfg(feature = "test-support")]
    pub(in super::super) fn is_waiting(&self, correlation: &CorrelationId) -> bool {
        self.lock().values().any(|socket| {
            socket
                .pending(correlation)
                .is_some_and(|waiter| !waiter.answer.is_canceled())
        })
    }
}

pub(super) struct PendingAttempt<'a> {
    arrived: oneshot::Receiver<()>,
    deadline: SyncTime,
    calls: &'a PendingMacCalls,
    socket_tag: String,
    correlation_id: CorrelationId,
}

impl Drop for PendingAttempt<'_> {
    fn drop(&mut self) {
        self.calls.retire(&self.socket_tag, &self.correlation_id);
    }
}
