//! Codex route admission scoped to active Codex Sessions, not the ACP socket.
use crate::acp_connection_dispatch::route_codex_sessions;
use crate::{
    AcpConnectionContext, AcpConnectionInputs, AcpFrontendClose, AcpOutputSender, AcpRouteFuture,
    AcpRouterChannels, AcpSessionRoute, bounded_acp_output,
};
use collaboration_protocol::UuidIdentity;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::Arc,
};
use tokio::{sync::mpsc, task::JoinHandle};
use tokio_util::sync::CancellationToken;

/// The Host owns the generation gate and constructs one admitted Codex view.
pub trait CodexAdmissionSource: Send + Sync {
    fn acquire(&self) -> io::Result<AcpConnectionInputs>;
    fn managed_access(&self) -> Option<&dyn CodexSessionAccess> {
        None
    }
    fn turn_observer(&self) -> Option<Arc<dyn crate::CodexPromptTurnObserver>> {
        None
    }
}

/// The private ACP socket has no proof of the creating session. Authenticated starts
/// arrive in process, while a load can restore the registered thread's own credential.
pub trait CodexSessionAccess: Send + Sync {
    fn refuse_unproven(
        &self,
        operation: collaboration_protocol::OperationId,
    ) -> collaboration_protocol::ConversationOperationFailure;
    fn require_open<'a>(
        &'a self,
        session_id: &'a str,
    ) -> std::pin::Pin<
        Box<
            dyn Future<
                    Output = Result<(), collaboration_protocol::ConversationOperationFailureKind>,
                > + Send
                + 'a,
        >,
    >;
    fn restore<'a>(
        &'a self,
        session_id: &'a str,
    ) -> std::pin::Pin<Box<dyn Future<Output = io::Result<()>> + Send + 'a>>;
    /// What a thread of the Router is given when Codex loads it: worked out now, with the
    /// session's own credential. `None` for a chat that a person opened.
    fn thread_servers<'a>(
        &'a self,
        session_id: &'a str,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = io::Result<Option<crate::RouterThreadServers>>> + Send + 'a>,
    >;
}

pub fn lazy_codex_session_route(
    admission: Arc<dyn CodexAdmissionSource>,
    service_id: UuidIdentity,
) -> Box<dyn AcpSessionRoute> {
    Box::new(LazyCodexSessionRoute {
        admission,
        service_id,
    })
}

struct LazyCodexSessionRoute {
    service_id: UuidIdentity,
    admission: Arc<dyn CodexAdmissionSource>,
}

impl AcpSessionRoute for LazyCodexSessionRoute {
    fn endpoint_id(&self) -> &str {
        "codex-local"
    }

    fn run(
        self: Box<Self>,
        router: AcpRouterChannels,
        context: AcpConnectionContext,
    ) -> AcpRouteFuture {
        Box::pin(serve_lazy_codex_sessions(
            router,
            self.admission,
            self.service_id,
            context.frontend_close,
        ))
    }
}

struct ActiveGeneration {
    epoch: u64,
    input: AcpOutputSender,
    closed: CancellationToken,
    retirement: CancellationToken,
    task: JoinHandle<()>,
    session_ids: BTreeSet<String>,
    pending: BTreeMap<String, Value>,
}

enum GenerationEvent {
    Frame { epoch: u64, frame: Value },
    Retired { epoch: u64 },
    Closed { epoch: u64 },
}

fn unavailable(id: Value, reason: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":reason}})
}

async fn retire_active_generation(
    active: &mut Option<ActiveGeneration>,
    retired_sessions: &mut BTreeSet<String>,
    output: &AcpOutputSender,
) -> io::Result<()> {
    let Some(current) = active.take() else {
        return Ok(());
    };
    current.closed.cancel();
    current.task.abort();
    retired_sessions.extend(current.session_ids);
    for (_, id) in current.pending {
        output
            .send(unavailable(id, "Codex generation retired"))
            .await?;
    }
    Ok(())
}

async fn serve_lazy_codex_sessions(
    mut router: AcpRouterChannels,
    admission: Arc<dyn CodexAdmissionSource>,
    service_id: UuidIdentity,
    frontend_close: AcpFrontendClose,
) -> io::Result<()> {
    let (event_sender, mut event_receiver) = mpsc::channel::<GenerationEvent>(1024);
    let mut active: Option<ActiveGeneration> = None;
    let mut retired_sessions = BTreeSet::<String>::new();
    let mut next_epoch = 0_u64;
    loop {
        tokio::select! {
            _ = router.closed.cancelled() => break,
            event = event_receiver.recv() => {
                let Some(event) = event else { break; };
                match event {
                    GenerationEvent::Frame { epoch, frame } => {
                        let Some(current) = active.as_mut().filter(|current| current.epoch == epoch) else { continue; };
                        if let Some(id) = frame.get("id") {
                            let key = id.to_string();
                            if current.pending.remove(&key).is_some()
                                && let Some(session_id) = frame.pointer("/result/sessionId").and_then(Value::as_str) {
                                retired_sessions.remove(session_id);
                                current.session_ids.insert(session_id.to_owned());
                            }
                        }
                        router.output.send(frame).await?;
                    }
                    GenerationEvent::Retired { epoch } | GenerationEvent::Closed { epoch } => {
                        if active.as_ref().is_none_or(|current| current.epoch != epoch) { continue; }
                        retire_active_generation(&mut active, &mut retired_sessions, &router.output).await?;
                    }
                }
            }
            frame = router.input.recv() => {
                let Some(frame) = frame else { break; };
                if active.as_ref().is_some_and(|current| current.retirement.is_cancelled()) {
                    retire_active_generation(&mut active, &mut retired_sessions, &router.output).await?;
                }
                let method = frame.get("method").and_then(Value::as_str).unwrap_or("");
                let id = frame.get("id").cloned();
                let session_id = frame.pointer("/params/sessionId").and_then(Value::as_str);
                if let Some(access) = admission.managed_access() {
                    if method == "session/new" {
                        if let Some(id) = id {
                            let operation = frame.pointer("/params/_meta/codexRouter/operationId")
                                .and_then(Value::as_str)
                                .and_then(|raw| collaboration_protocol::OperationId::try_from(raw.to_owned()).ok());
                            let reply = match operation {
                                Some(operation) => {
                                    let refusal = access.refuse_unproven(operation);
                                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":refusal.message,"data":refusal}})
                                }
                                None => unavailable(id, "Create requires a UUIDv7 operation ID"),
                            };
                            router.output.send(reply).await?;
                        }
                        continue;
                    }
                    if matches!(method, "session/load" | "session/resume" | "session/prompt")
                        && let Some(session)=session_id
                        && let Err(kind)=access.require_open(session).await {
                        if let Some(id)=id {
                            use collaboration_protocol::ConversationOperationFailureKind as Kind;
                            let message=match kind {
                                Kind::SessionClosed=>"session closed — reopen explicitly before loading or prompting",
                                Kind::SessionArchived=>"session archived",
                                _=>"Codex session state unavailable",
                            };
                            router.output.send(json!({"jsonrpc":"2.0","id":id,"error":{
                                "code":-32000,"message":message,"data":{"kind":kind,"stage":"admission","effect":"none","message":message}
                            }})).await?;
                        }
                        continue;
                    }
                    if matches!(method, "session/load" | "session/resume") && let Some(session) = session_id
                        && access.restore(session).await.is_err() {
                        if let Some(id) = id {
                            router.output.send(unavailable(id, "Codex session credentials unavailable")).await?;
                        }
                        continue;
                    }
                }
                let admission_request = matches!(method, "session/new" | "session/load" | "session/resume" | "session/list");
                if !admission_request && session_id.is_some_and(|id| retired_sessions.contains(id)) {
                    if let Some(id) = id { router.output.send(unavailable(id, "Codex session generation retired")).await?; }
                    continue;
                }
                if active.is_none() && admission_request {
                    match admission.acquire() {
                        Err(error) => {
                            if let Some(id) = id { router.output.send(unavailable(id, &format!("Codex backend unavailable: {error}"))).await?; }
                            continue;
                        }
                        Ok(inputs) => {
                            next_epoch = next_epoch.saturating_add(1);
                            let epoch = next_epoch;
                            let retired = inputs.retired.clone();
                            let closed = router.closed.child_token();
                            let (input, input_receiver) = bounded_acp_output(closed.clone());
                            let (output, mut output_receiver) = bounded_acp_output(closed.clone());
                            let inner = AcpRouterChannels { input: input_receiver, output, closed: closed.clone() };
                            let sender = event_sender.clone();
                            let local_service = service_id.clone();
                            let peer_disconnected = frontend_close.peer_disconnected.clone();
                            let host_tasks = inputs.holder.host_tasks();
                            let turn_observer = admission.turn_observer();
                            #[cfg(feature = "test-support")]
                            let disposal = crate::test_support::binding_preservation::ObserveGenerationDisposal(crate::test_support::binding_preservation::current());
                            let generation_task = async move {
                                #[cfg(feature = "test-support")]
                                let _disposal = disposal;
                                let run = route_codex_sessions(
                                    inner,
                                    inputs,
                                    Some(local_service),
                                    turn_observer,
                                );
                                let forward = async {
                                    while let Some(frame) = output_receiver.recv().await {
                                        if sender.send(GenerationEvent::Frame { epoch, frame: (*frame).clone() }).await.is_err() { break; }
                                    }
                                };
                                // A detached prompt may still own an output sender after handoff.
                                let forward_until_peer_disconnected = async {
                                    tokio::select! {
                                        () = peer_disconnected.cancelled() => {},
                                        () = forward => {},
                                    }
                                };
                                let (_run_result, ()) = tokio::join!(run, forward_until_peer_disconnected);
                                let _sent = sender.send(GenerationEvent::Closed { epoch }).await;
                            };
                            #[cfg(feature = "test-support")]
                            let generation_task = crate::test_support::binding_preservation::scope(crate::test_support::binding_preservation::current(), generation_task);
                            // Count the generation before EOF can detach its outer handle.
                            let task = host_tasks.spawn(generation_task);
                            let sender = event_sender.clone();
                            let watcher_closed = router.closed.clone();
                            let retirement = retired.clone();
                            tokio::spawn(async move {
                                tokio::select! {
                                    () = retired.cancelled() => {
                                        let _sent = sender.send(GenerationEvent::Retired { epoch }).await;
                                    }
                                    () = watcher_closed.cancelled() => {}
                                }
                            });
                            active = Some(ActiveGeneration { epoch, input, closed, retirement, task, session_ids: BTreeSet::new(), pending: BTreeMap::new() });
                        }
                    }
                }
                let Some(current) = active.as_mut() else {
                    if let Some(id) = id { router.output.send(unavailable(id, "Codex session unavailable")).await?; }
                    continue;
                };
                if let Some(id) = id {
                    current.pending.insert(id.to_string(), id);
                }
                current.input.send((*frame).clone()).await?;
            }
        }
    }
    if let Some(current) = active {
        current.closed.cancel();
        #[cfg(feature = "test-support")]
        let probe = crate::test_support::binding_preservation::current();
        #[cfg(feature = "test-support")]
        if let Some(probe) = &probe {
            if probe.phase().holds_registry_handoff() {
                tokio::select! {
                    () = probe.reached.cancelled() => {},
                    () = probe.generation_disposed.cancelled() => {},
                    () = probe.abandoned.cancelled() => {},
                }
            } else {
                tokio::select! {
                    () = probe.generation_disposed.cancelled() => {},
                    () = probe.abandoned.cancelled() => {},
                }
            }
        }
        if !frontend_close.peer_disconnected.is_cancelled()
            || frontend_close.host_stop.is_cancelled()
            || current.retirement.is_cancelled()
        {
            current.task.abort();
        }
        #[cfg(feature = "test-support")]
        if let Some(probe) = probe {
            probe.lazy_close_issued.cancel();
        }
    }
    Ok(())
}
