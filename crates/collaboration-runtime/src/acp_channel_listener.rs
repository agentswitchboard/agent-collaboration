//! Owner-private ACP ingress for Codex and provider Sessions.
use crate::ProviderAcpSessionRoute;
use crate::private_socket_listener::PrivateSocketListener;
use crate::{CodexBackendDirectory, CodexBackendUse};
use codex_acp_adapter::{
    AcpConnectionInputs, AcpFirstRequestGate, AcpSchemaCatalog, AcpSessionRoute, AcpStoredSessions,
    CodexAdmissionSource, lazy_codex_session_route, serve_acp_router_connection_until_with_gate,
};
use collaboration_contracts::SessionCommandPort;
use collaboration_contracts::SessionEventHub;
use collaboration_protocol::{SessionRef, UuidIdentity};
use message_board::SessionEndpointRef;
use std::{io, os::fd::AsFd, path::Path, sync::Arc};
use switchboard_local_peer_auth::{OwnProgram, OwnProgramPolicy, PeerVerificationTracker};
use tokio::{sync::Semaphore, task::JoinSet};
use tokio_util::sync::CancellationToken;

const ACP_PRE_AUTH_CONNECTION_LIMIT: usize = 64;

pub struct AcpChannelListener {
    socket: PrivateSocketListener,
    service_id: UuidIdentity,
    servers: Arc<dyn CodexBackendDirectory>,
    stored_sessions: Arc<dyn AcpStoredSessions>,
    holder: Arc<crate::UnmaterializedThreadHolder>,
    recorder: Arc<dyn codex_acp_adapter::ConversationOperationRecorder>,
    scratch_scopes: Arc<dyn codex_acp_adapter::ScratchScopeRegister>,
    providers: Vec<ProviderRouteBackend>,
    permits: Arc<Semaphore>,
    pre_auth_permits: Arc<Semaphore>,
    own_program_policy: OwnProgramPolicy,
    peer_tracker: Arc<PeerVerificationTracker>,
    codex_turn_observer: Option<Arc<dyn codex_acp_adapter::CodexPromptTurnObserver>>,
    #[cfg(test)]
    fail_accept: bool,
    #[cfg(all(test, target_os = "macos"))]
    initial_peer_admitted: Option<tokio::sync::watch::Sender<usize>>,
}
impl AcpChannelListener {
    pub fn bind(
        path: &Path,
        service_id: UuidIdentity,
        servers: impl Into<Arc<dyn CodexBackendDirectory>>,
        stored_sessions: Arc<dyn AcpStoredSessions>,
        holder: Arc<crate::UnmaterializedThreadHolder>,
        recorder: Arc<dyn codex_acp_adapter::ConversationOperationRecorder>,
        scratch_scopes: Arc<dyn codex_acp_adapter::ScratchScopeRegister>,
    ) -> io::Result<Self> {
        let _schema = AcpSchemaCatalog::load().map_err(io::Error::other)?;
        let servers = servers.into();
        servers
            .shared()
            .gate
            .track_approvals(holder.approvals().clone())?;
        Ok(Self {
            socket: PrivateSocketListener::bind(path)?,
            service_id,
            servers,
            stored_sessions,
            holder,
            recorder,
            scratch_scopes,
            providers: Vec::new(),
            permits: Arc::new(Semaphore::new(32)),
            pre_auth_permits: Arc::new(Semaphore::new(ACP_PRE_AUTH_CONNECTION_LIMIT)),
            own_program_policy: OwnProgramPolicy::for_current_build(),
            peer_tracker: Arc::new(PeerVerificationTracker::new()),
            codex_turn_observer: None,
            #[cfg(test)]
            fail_accept: false,
            #[cfg(all(test, target_os = "macos"))]
            initial_peer_admitted: None,
        })
    }
    #[cfg(all(test, target_os = "macos"))]
    #[must_use]
    pub(crate) fn with_initial_peer_admitted_watch(
        mut self,
        sender: tokio::sync::watch::Sender<usize>,
    ) -> Self {
        self.initial_peer_admitted = Some(sender);
        self
    }
    #[must_use]
    pub fn with_own_program_policy(mut self, policy: OwnProgramPolicy) -> Self {
        self.own_program_policy = policy;
        self
    }
    #[must_use]
    pub fn with_codex_turn_observer(
        mut self,
        observer: Arc<dyn codex_acp_adapter::CodexPromptTurnObserver>,
    ) -> Self {
        self.codex_turn_observer = Some(observer);
        self
    }
    #[must_use]
    pub fn with_connection_budget(mut self, permits: Arc<Semaphore>) -> Self {
        self.permits = permits;
        self
    }
    #[must_use]
    pub fn with_provider_session_backend(
        mut self,
        endpoint: SessionEndpointRef,
        commands: Arc<dyn SessionCommandPort>,
        events: Arc<dyn SessionEventHub>,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> Self {
        self.providers.push(ProviderRouteBackend {
            endpoint,
            commands,
            events,
            clock,
        });
        self
    }
    pub async fn run(self, shutdown: CancellationToken) -> io::Result<()> {
        let mut tasks = JoinSet::new();
        // Connections stop on the listener's shutdown, or when it fails.
        let connections_stop = shutdown.child_token();
        let result = loop {
            tokio::select! {
                _ = shutdown.cancelled() => break Ok(()),
                completed = tasks.join_next(), if !tasks.is_empty() => { let _ = completed; },
                accepted = async {
                    #[cfg(test)]
                    if self.fail_accept {
                        return Err(io::Error::other("injected ACP accept failure"));
                    }
                    self.socket.listener.accept().await
                } => {
                    let (stream, _) = match accepted { Ok(pair) => pair, Err(error) => break Err(error) };
                    let Ok(pre_auth_permit) = Arc::clone(&self.pre_auth_permits).try_acquire_owned() else { continue; };
                    let permits = Arc::clone(&self.permits);
                    let service_id = self.service_id.clone();
                    let servers = self.servers.clone();
                    let stored_sessions = Arc::clone(&self.stored_sessions);
                    let holder = Arc::clone(&self.holder);
                    let recorder = Arc::clone(&self.recorder);
                    let scratch_scopes = Arc::clone(&self.scratch_scopes);
                    let turn_observer = self.codex_turn_observer.clone();
                    let providers = self.providers.clone();
                    let stop = connections_stop.child_token();
                    let policy = self.own_program_policy.clone();
                    let peer_tracker = Arc::clone(&self.peer_tracker);
                    #[cfg(test)]
                    let probe = codex_acp_adapter::test_support::binding_preservation::current()
                        .filter(|probe| probe.is_armed());
                    #[cfg(all(test, target_os = "macos"))]
                    let initial_peer_admitted = self.initial_peer_admitted.clone();
                    tasks.spawn(async move {
                        let initial_peer = crate::verify_unix_socket_peer(
                            stream.as_fd().try_clone_to_owned(),
                            policy.clone(),
                            &OwnProgram::ALL,
                            "codex-acp.sock",
                            &peer_tracker,
                        )
                        .await;
                        drop(pre_auth_permit);
                        if initial_peer.is_none() {
                            return Ok(());
                        }
                        #[cfg(all(test, target_os = "macos"))]
                        if let Some(sender) = &initial_peer_admitted {
                            sender.send_modify(|count| *count += 1);
                        }
                        let Ok(_permit) = permits.try_acquire_owned() else {
                            return Ok(());
                        };
                        let admission = GateCodexAdmissionSource {
                            servers,
                            stored_sessions,
                            holder,
                            recorder,
                            scratch_scopes,
                            turn_observer,
                        };
                        let mut routes: Vec<Box<dyn AcpSessionRoute>> = vec![
                            lazy_codex_session_route(Arc::new(admission), service_id),
                        ];
                        routes.extend(providers.into_iter().map(|provider| {
                            let route = ProviderAcpSessionRoute::new(
                                provider.endpoint,
                                provider.commands,
                                provider.events,
                                provider.clock,
                            );
                            Box::new(route) as Box<dyn AcpSessionRoute>
                        }));
                        let peer_fd = stream.as_fd().try_clone_to_owned();
                        let gate: AcpFirstRequestGate = Box::new(move || {
                            Box::pin(async move {
                                crate::verify_unix_socket_peer(
                                    peer_fd,
                                    policy,
                                    &OwnProgram::ALL,
                                    "codex-acp.sock",
                                    &peer_tracker,
                                )
                                .await
                                .is_some()
                            })
                        });
                        let connection = serve_acp_router_connection_until_with_gate(
                            stream,
                            routes,
                            stop,
                            Some(gate),
                        );
                        #[cfg(test)]
                        let connection = codex_acp_adapter::test_support::binding_preservation::scope(probe, connection);
                        connection.await
                    });
                }
            }
        };
        // Each connection ends through its own cleanup on the shutdown token
        // and joins its routes. Provider routes join their prompt and observer
        // tasks; the lazy Codex route aborts its inner generation task without
        // awaiting it.
        connections_stop.cancel();
        while tasks.join_next().await.is_some() {}
        if result.is_err() {
            self.servers.shared().gate.retire()?;
        }
        #[cfg(test)]
        if let Some(probe) = codex_acp_adapter::test_support::binding_preservation::current() {
            probe.listener_draining.cancel();
        }
        self.holder.drain_host_tasks().await;
        result
    }
}

#[derive(Clone)]
struct ProviderRouteBackend {
    endpoint: SessionEndpointRef,
    commands: Arc<dyn SessionCommandPort>,
    events: Arc<dyn SessionEventHub>,
    clock: Arc<dyn router_clock::RuntimeClock>,
}

struct GateCodexAdmissionSource {
    servers: Arc<dyn CodexBackendDirectory>,
    stored_sessions: Arc<dyn AcpStoredSessions>,
    holder: Arc<crate::UnmaterializedThreadHolder>,
    recorder: Arc<dyn codex_acp_adapter::ConversationOperationRecorder>,
    scratch_scopes: Arc<dyn codex_acp_adapter::ScratchScopeRegister>,
    turn_observer: Option<Arc<dyn codex_acp_adapter::CodexPromptTurnObserver>>,
}

impl CodexAdmissionSource for GateCodexAdmissionSource {
    fn managed_access(&self) -> Option<&dyn codex_acp_adapter::CodexSessionAccess> {
        self.holder.managed_access()
    }

    fn turn_observer(&self) -> Option<Arc<dyn codex_acp_adapter::CodexPromptTurnObserver>> {
        self.turn_observer.clone()
    }

    fn acquire<'a>(
        &'a self,
        session: Option<&'a str>,
    ) -> futures_util::future::BoxFuture<'a, io::Result<AcpConnectionInputs>> {
        Box::pin(async move {
            let shared = self.servers.shared();
            let backend = match session {
                None => shared.clone(),
                Some(session) => {
                    let target = SessionRef {
                        endpoint: shared.endpoint.clone(),
                        session_id: session.to_owned().try_into().map_err(io::Error::other)?,
                    };
                    self.servers
                        .for_session(&target, CodexBackendUse::Dispatch)
                        .await
                        .map_err(io::Error::other)?
                }
            };
            let admission = backend.gate.acquire()?;
            let schemas = admission
                .schemas()
                .filter(|schemas| schemas.supports_server_messages())
                .ok_or_else(|| io::Error::other("Codex payload schemas unavailable"))?;
            Ok(AcpConnectionInputs {
                backend_path: admission.backend_path().to_owned(),
                generation: admission.generation().clone(),
                schemas,
                stored_sessions: Arc::clone(&self.stored_sessions),
                holder: Arc::clone(&self.holder)
                    as Arc<dyn codex_acp_adapter::UnmaterializedBindingStore>,
                recorder: Arc::clone(&self.recorder),
                retired: admission.retirement(),
                closing: admission.closing(),
                scratch_scopes: Arc::clone(&self.scratch_scopes),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NativeGenerationGate;
    use codex_acp_adapter::{NativeStoredSessions, UnmaterializedBindingStore};
    use serde_json::json;
    use std::{os::unix::fs::DirBuilderExt, time::Duration};

    #[tokio::test]
    async fn accept_failure_retires_generation_before_draining_host_tasks() {
        let root = std::env::temp_dir().join(format!("acp-accept-failure-{}", std::process::id()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        let gate = NativeGenerationGate::default();
        gate.activate(
            serde_json::from_value(
                json!({"serviceEpoch":"00000000-0000-4000-8000-000000000001","generation":1}),
            )
            .unwrap(),
            root.join("backend.sock"),
            None,
        )
        .unwrap();
        let retirement = gate.acquire().unwrap().retirement();
        let holder = Arc::new(crate::UnmaterializedThreadHolder::new());
        holder
            .host_tasks()
            .spawn(async move { retirement.cancelled().await });
        let mut listener = AcpChannelListener::bind(
            &root.join("acp.sock"),
            "00000000-0000-4000-8000-000000000001"
                .to_owned()
                .try_into()
                .unwrap(),
            crate::NativeControlBackend::shared_for_test(&root, gate.clone()),
            Arc::new(NativeStoredSessions::new(root.clone(), "fixture".into())),
            holder,
            Arc::new(crate::UnavailableConversationOperationRecorder),
            Arc::new(crate::OpenScratchScopes::new()),
        )
        .unwrap();
        listener.fail_accept = true;
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            listener.run(CancellationToken::new()),
        )
        .await
        .expect("listener failure should reach Host before tracked drain blocks");
        assert!(result.is_err());
        assert!(
            gate.acquire().is_err(),
            "failed listener must retire native admission"
        );
        std::fs::remove_dir(root).unwrap();
    }
}

#[cfg(test)]
pub(crate) fn test_acp_policy() -> OwnProgramPolicy {
    #[cfg(target_os = "macos")]
    {
        OwnProgramPolicy::pinned_test(vec![
            switchboard_local_peer_auth::PinnedTestProgram::current_process(OwnProgram::Router)
                .expect("test binary must be signed to pin Router"),
        ])
    }
    #[cfg(not(target_os = "macos"))]
    {
        OwnProgramPolicy::for_current_build()
    }
}

#[cfg(test)]
#[path = "acp_channel_binding_preservation_test.rs"]
mod binding_preservation_tests;

#[cfg(test)]
#[path = "acp_channel_listener_peer_auth_test.rs"]
mod peer_auth_tests;
