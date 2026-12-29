//! The Codex servers that one client connection uses. Each session stays on the server it
//! was opened on, and a server that ends takes only its own sessions with it.
use crate::acp_connection_dispatch::route_codex_sessions;
use crate::{
    AcpConnectionInputs, AcpFrontendClose, AcpOutputSender, AcpRouterChannels, bounded_acp_output,
};
use collaboration_protocol::{CodexGeneration, UuidIdentity};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};
use tokio::{sync::mpsc, task::JoinHandle};
use tokio_util::sync::CancellationToken;

/// One request that a server has not answered yet.
struct PendingRequest {
    id: Value,
    /// The session this request loads, when it was not on the server before.
    loading: Option<String>,
}

struct ActiveServer {
    generation: CodexGeneration,
    input: AcpOutputSender,
    closed: CancellationToken,
    retirement: CancellationToken,
    closing: CancellationToken,
    task: JoinHandle<()>,
    session_ids: BTreeSet<String>,
    pending: BTreeMap<String, PendingRequest>,
}

/// Names one server on this connection.
pub(crate) type ServerKey = u64;

pub(crate) enum ServerEvent {
    Frame { server: ServerKey, frame: Value },
    Ended { server: ServerKey },
}

pub(crate) fn unavailable(id: Value, reason: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":reason}})
}

pub(crate) struct ConnectionServers {
    turn_observer: Option<std::sync::Arc<dyn crate::CodexPromptTurnObserver>>,
    active: BTreeMap<ServerKey, ActiveServer>,
    /// The server that takes calls without a session.
    shared: Option<ServerKey>,
    /// Sessions whose server ended. They work again once they are loaded again.
    retired_sessions: BTreeSet<String>,
    last_key: ServerKey,
    events: mpsc::Sender<ServerEvent>,
    output: AcpOutputSender,
    connection_closed: CancellationToken,
    service_id: UuidIdentity,
    peer_disconnected: CancellationToken,
}

impl ConnectionServers {
    pub(crate) fn new(
        output: AcpOutputSender,
        connection_closed: CancellationToken,
        service_id: UuidIdentity,
        turn_observer: Option<std::sync::Arc<dyn crate::CodexPromptTurnObserver>>,
        frontend_close: &AcpFrontendClose,
    ) -> (Self, mpsc::Receiver<ServerEvent>) {
        let (events, received) = mpsc::channel(1024);
        let servers = Self {
            turn_observer,
            active: BTreeMap::new(),
            shared: None,
            retired_sessions: BTreeSet::new(),
            last_key: 0,
            events,
            output,
            connection_closed,
            service_id,
            peer_disconnected: frontend_close.peer_disconnected.clone(),
        };
        (servers, received)
    }

    pub(crate) fn shared(&self) -> Option<ServerKey> {
        self.shared
    }

    /// The shared server, or else any that this connection uses.
    pub(crate) fn any(&self) -> Option<ServerKey> {
        self.shared.or_else(|| self.active.keys().next().copied())
    }

    pub(crate) fn of_session(&self, session: &str) -> Option<ServerKey> {
        self.active
            .iter()
            .find(|(_, server)| server.session_ids.contains(session))
            .map(|(key, _)| *key)
    }

    pub(crate) fn lost_session(&self, session: &str) -> bool {
        self.retired_sessions.contains(session)
    }

    /// The running route to this server, started if the connection has none yet.
    pub(crate) fn open(&mut self, inputs: AcpConnectionInputs, shared: bool) -> ServerKey {
        let known = self
            .active
            .iter()
            .find(|(_, server)| server.generation == inputs.generation);
        let key = match known {
            Some((key, _)) => *key,
            None => self.start(inputs),
        };
        if shared {
            self.shared = Some(key);
        }
        key
    }

    fn start(&mut self, inputs: AcpConnectionInputs) -> ServerKey {
        self.last_key = self.last_key.saturating_add(1);
        let server = self.last_key;
        let retired = inputs.retired.clone();
        let closing = inputs.closing.clone();
        let generation = inputs.generation.clone();
        let closed = self.connection_closed.child_token();
        let (input, input_receiver) = bounded_acp_output(closed.clone());
        let (output, mut output_receiver) = bounded_acp_output(closed.clone());
        let inner = AcpRouterChannels {
            input: input_receiver,
            output,
            closed: closed.clone(),
        };
        let events = self.events.clone();
        let service_id = self.service_id.clone();
        let peer_disconnected = self.peer_disconnected.clone();
        let host_tasks = inputs.holder.host_tasks();
        #[cfg(feature = "test-support")]
        let disposal = crate::test_support::binding_preservation::ObserveGenerationDisposal(
            crate::test_support::binding_preservation::current(),
        );
        let turn_observer = self.turn_observer.clone();
        let route = async move {
            #[cfg(feature = "test-support")]
            let _disposal = disposal;
            let run = route_codex_sessions(inner, inputs, Some(service_id), turn_observer);
            let forward = async {
                while let Some(frame) = output_receiver.recv().await {
                    let frame = ServerEvent::Frame {
                        server,
                        frame: (*frame).clone(),
                    };
                    if events.send(frame).await.is_err() {
                        break;
                    }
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
            let _sent = events.send(ServerEvent::Ended { server }).await;
        };
        #[cfg(feature = "test-support")]
        let route = crate::test_support::binding_preservation::scope(
            crate::test_support::binding_preservation::current(),
            route,
        );
        // Count the generation before EOF can detach its outer handle.
        let task = host_tasks.spawn(route);
        let events = self.events.clone();
        let connection_closed = self.connection_closed.clone();
        let retirement = retired.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = retired.cancelled() => {
                    let _sent = events.send(ServerEvent::Ended { server }).await;
                }
                () = connection_closed.cancelled() => {}
            }
        });
        self.active.insert(
            server,
            ActiveServer {
                generation,
                input,
                closed,
                retirement,
                closing,
                task,
                session_ids: BTreeSet::new(),
                pending: BTreeMap::new(),
            },
        );
        server
    }

    /// Send one frame of the client to a server. A load names its session here, because
    /// its reply does not.
    pub(crate) async fn send(
        &mut self,
        key: ServerKey,
        frame: Value,
        loads: Option<&str>,
    ) -> io::Result<()> {
        let id = frame.get("id").cloned();
        let Some(server) = self.active.get_mut(&key) else {
            return self.refuse(id, "Codex session unavailable").await;
        };
        if server.closing.is_cancelled()
            && frame.get("method").and_then(Value::as_str) == Some("session/prompt")
        {
            return self
                .refuse(
                    id,
                    "This session's account is signing in or its Codex server stops; send it again in a moment",
                )
                .await;
        }
        let loading = loads
            .filter(|session| server.session_ids.insert((*session).to_owned()))
            .map(str::to_owned);
        if let Some(id) = id {
            server
                .pending
                .insert(id.to_string(), PendingRequest { id, loading });
        }
        server.input.send(frame).await
    }

    pub(crate) async fn refuse(&self, id: Option<Value>, reason: &str) -> io::Result<()> {
        match id {
            Some(id) => self.output.send(unavailable(id, reason)).await,
            None => Ok(()),
        }
    }

    pub(crate) async fn receive(&mut self, event: ServerEvent) -> io::Result<()> {
        match event {
            ServerEvent::Frame { server: key, frame } => {
                let Some(server) = self.active.get_mut(&key) else {
                    return Ok(());
                };
                let answered = frame
                    .get("id")
                    .and_then(|id| server.pending.remove(&id.to_string()));
                if let Some(answered) = answered {
                    let created = frame.pointer("/result/sessionId").and_then(Value::as_str);
                    if let Some(session) = created {
                        self.retired_sessions.remove(session);
                        server.session_ids.insert(session.to_owned());
                    }
                    if let Some(session) = answered.loading {
                        if frame.get("error").is_some() {
                            server.session_ids.remove(&session);
                        } else {
                            self.retired_sessions.remove(&session);
                        }
                    }
                }
                self.output.send(frame).await
            }
            ServerEvent::Ended { server } => self.end(server).await,
        }
    }

    /// Servers that were replaced or stopped before their event arrived.
    pub(crate) async fn end_retired(&mut self) -> io::Result<()> {
        let retired: Vec<_> = self
            .active
            .iter()
            .filter(|(_, server)| server.retirement.is_cancelled())
            .map(|(key, _)| *key)
            .collect();
        for key in retired {
            self.end(key).await?;
        }
        Ok(())
    }

    async fn end(&mut self, key: ServerKey) -> io::Result<()> {
        let Some(server) = self.active.remove(&key) else {
            return Ok(());
        };
        if self.shared == Some(key) {
            self.shared = None;
        }
        server.closed.cancel();
        server.task.abort();
        self.retired_sessions.extend(server.session_ids);
        for (_, request) in server.pending {
            self.output
                .send(unavailable(request.id, "Codex generation retired"))
                .await?;
        }
        Ok(())
    }

    /// The client's connection ended.
    #[cfg_attr(
        not(feature = "test-support"),
        expect(clippy::unused_async, reason = "Only a test's probe is waited for.")
    )]
    pub(crate) async fn close(self, frontend_close: &AcpFrontendClose) {
        for server in self.active.values() {
            server.closed.cancel();
        }
        if self.active.is_empty() {
            return;
        }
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
        for server in self.active.into_values() {
            if !frontend_close.peer_disconnected.is_cancelled()
                || frontend_close.host_stop.is_cancelled()
                || server.retirement.is_cancelled()
            {
                server.task.abort();
            }
        }
        #[cfg(feature = "test-support")]
        if let Some(probe) = probe {
            probe.lazy_close_issued.cancel();
        }
    }
}
