//! Codex app-server protocol transport for Router-owned provider sessions.
use crate::app_server_event_forwarding::AppServerEventForwarding;
use crate::app_server_event_forwarding::historical_turns;
use crate::app_server_model_catalog::render_model_list;
use crate::private_socket_listener::PrivateSocketListener;
use collaboration_contracts::CommandContent;
use collaboration_contracts::CreateSessionCommand;
use collaboration_contracts::HubEvent;
use collaboration_contracts::HubSessionSummary;
use collaboration_contracts::PromptSessionCommand;
use collaboration_contracts::ProviderModelEntry;
use collaboration_contracts::SessionCommandPort;
use collaboration_contracts::SessionEventAttachment;
use collaboration_contracts::SessionEventHub;
use collaboration_contracts::SessionEventHubError;
use collaboration_contracts::SessionSettingsCommand;
use collaboration_contracts::SessionSteerOutcome;
use collaboration_contracts::SessionTargetCommand;
use collaboration_contracts::SteerSessionCommand;
use futures_util::{SinkExt, StreamExt};
use message_board::{Identity, SessionEndpointRef, SessionRef};
use serde_json::{Value, json};
use session_event_model::SessionEvent;
use std::{
    collections::{HashMap, HashSet},
    io,
    os::fd::AsFd,
    path::{Path, PathBuf},
    sync::Arc,
};
use switchboard_local_peer_auth::{OwnProgram, OwnProgramPolicy, PeerVerificationTracker};
use tokio::{
    net::UnixStream,
    sync::{Semaphore, mpsc},
    task::{AbortHandle, JoinSet},
};
use tokio_tungstenite::{accept_async, tungstenite::Message};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub struct RouterSessionAppServerContext {
    endpoint: SessionEndpointRef,
    actor: Identity,
    commands: Arc<dyn SessionCommandPort>,
    events: Arc<dyn SessionEventHub>,
    model_catalog: Arc<dyn crate::SessionModelCatalog>,
    project_trust: Option<Arc<dyn codex_native_integration::CodexProjectTrustLookup>>,
}

impl RouterSessionAppServerContext {
    pub fn new(
        endpoint: SessionEndpointRef,
        actor: Identity,
        commands: Arc<dyn SessionCommandPort>,
        events: Arc<dyn SessionEventHub>,
        model_catalog: Arc<dyn crate::SessionModelCatalog>,
    ) -> Self {
        Self {
            endpoint,
            actor,
            commands,
            events,
            model_catalog,
            project_trust: None,
        }
    }

    #[must_use]
    pub fn with_project_trust(
        mut self,
        lookup: Arc<dyn codex_native_integration::CodexProjectTrustLookup>,
    ) -> Self {
        self.project_trust = Some(lookup);
        self
    }
}

const APP_SERVER_PRE_AUTH_CONNECTION_LIMIT: usize = 64;

pub struct RouterSessionAppServerListener {
    socket: PrivateSocketListener,
    context: Arc<RouterSessionAppServerContext>,
    permits: Arc<Semaphore>,
    pre_auth_permits: Arc<Semaphore>,
    own_program_policy: OwnProgramPolicy,
    peer_tracker: Arc<PeerVerificationTracker>,
    #[cfg(all(test, target_os = "macos"))]
    initial_peer_admitted: Option<tokio::sync::watch::Sender<usize>>,
}

impl RouterSessionAppServerListener {
    /// The caller selects a per-provider path under its private router-sessions
    /// directory. The existing socket path is never replaced.
    pub fn bind(
        socket_path: &Path,
        context: Arc<RouterSessionAppServerContext>,
    ) -> io::Result<Self> {
        Ok(Self {
            socket: PrivateSocketListener::bind(socket_path)?,
            context,
            permits: Arc::new(Semaphore::new(32)),
            pre_auth_permits: Arc::new(Semaphore::new(APP_SERVER_PRE_AUTH_CONNECTION_LIMIT)),
            own_program_policy: OwnProgramPolicy::for_current_build(),
            peer_tracker: Arc::new(PeerVerificationTracker::new()),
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

    pub async fn run(self, shutdown: CancellationToken) -> io::Result<()> {
        let mut connections = JoinSet::new();
        let result = loop {
            tokio::select! {
                _ = shutdown.cancelled() => break Ok(()),
                completed = connections.join_next(), if !connections.is_empty() => {
                    let _completed = completed;
                },
                accepted = self.socket.listener.accept() => {
                    let (stream, _) = match accepted {
                        Ok(pair) => pair,
                        Err(error) => break Err(error),
                    };
                    let Ok(pre_auth_permit) = Arc::clone(&self.pre_auth_permits).try_acquire_owned() else {
                        continue;
                    };
                    let permits = Arc::clone(&self.permits);
                    let context = Arc::clone(&self.context);
                    let policy = self.own_program_policy.clone();
                    let peer_tracker = Arc::clone(&self.peer_tracker);
                    #[cfg(all(test, target_os = "macos"))]
                    let initial_peer_admitted = self.initial_peer_admitted.clone();
                    connections.spawn(async move {
                        let initial_peer = crate::verify_unix_socket_peer(
                            stream.as_fd().try_clone_to_owned(),
                            policy.clone(),
                            &OwnProgram::APP_PROGRAMS,
                            "router-sessions",
                            &peer_tracker,
                        )
                        .await;
                        drop(pre_auth_permit);
                        if initial_peer.is_none() {
                            return;
                        }
                        #[cfg(all(test, target_os = "macos"))]
                        if let Some(sender) = &initial_peer_admitted {
                            sender.send_modify(|count| *count += 1);
                        }
                        let Ok(_permit) = permits.try_acquire_owned() else {
                            return;
                        };
                        let _result = serve_app_server_connection(
                            stream,
                            context,
                            policy,
                            peer_tracker,
                            false,
                            #[cfg(test)]
                            None,
                        )
                        .await;
                    });
                }
            }
        };
        connections.abort_all();
        while connections.join_next().await.is_some() {}
        result
    }
}

#[derive(Debug, thiserror::Error)]
enum ThreadMethodError {
    #[error("{message}")]
    StartRefused {
        allowed_count: Option<usize>,
        kind: collaboration_protocol::ConversationOperationFailureKind,
        effect: collaboration_protocol::ProviderOperationEffect,
        message: String,
    },
    #[error("skill selection is invalid or stale")]
    InvalidSelection,
    #[error("provider operation is unsupported")]
    Unsupported,
    #[error("thread/list is not available through the Router: {reason}")]
    UnavailableThreadOrdering { reason: &'static str },
    #[error("provider session is busy")]
    Busy,
    #[error("no active turn to steer")]
    NoActiveTurnToSteer,
    #[error("no active turn to interrupt")]
    NoActiveTurnToInterrupt,
    #[error("expected active turn id `{expected}` but found `{actual}`")]
    TurnMismatch { expected: String, actual: String },
    #[error("invalid thread parameters")]
    InvalidParams,
    #[error("setting context changed")]
    SettingsContextChanged,
    #[error("provider settings need resolution")]
    SettingsUnresolved,
    #[error("new session settings are invalid")]
    InvalidCreateSetting {
        target: Option<collaboration_protocol::SessionRef>,
        detail: Box<collaboration_protocol::InvalidProviderSetting>,
    },
    #[error("session was created without all requested settings")]
    CreatedWithoutSettings {
        target: Box<collaboration_protocol::SessionRef>,
        applied: Vec<collaboration_protocol::AppliedProviderSetting>,
        failed: Vec<collaboration_protocol::FailedProviderSetting>,
        not_applied: Vec<collaboration_protocol::NotAppliedProviderSetting>,
    },
    #[error("launch the Codex TUI with --cd <project> to choose where this provider session works")]
    WorkingDirectoryRequired,
    #[error("image input could not be read")]
    ImageUnreadable,
    #[error("image input exceeds the 1 MiB message limit")]
    ImageTooLarge,
    #[error("turn input exceeds the 1 MiB message limit")]
    PromptTooLarge,
    #[error("image input type is unsupported")]
    ImageUnsupportedType,
    #[error("thread not found")]
    NotFound,
    #[error("provider session unavailable")]
    Unavailable,
    #[error("{reason}")]
    RestoreFailed { reason: String },
}

#[derive(Debug, thiserror::Error)]
pub enum AppServerConnectionError {
    #[error("websocket connection failed")]
    WebSocket(#[from] tokio_tungstenite::tungstenite::Error),
    #[error("invalid JSON frame")]
    Json(#[from] serde_json::Error),
    #[error("session event hub unavailable")]
    HubUnavailable,
    #[error("app-server request worker unavailable")]
    RequestWorkerUnavailable,
}

struct HandledAppServerRequest {
    binding_attempt: Option<u64>,
    input_id: Option<session_event_model::InputId>,
    method: String,
    response: Value,
    post_response_frames: Vec<Value>,
    session_attachment: Option<(SessionRef, SessionEventAttachment)>,
}

async fn send_model_list_response(
    id: Value,
    session: Option<SessionRef>,
    catalog_reader: Arc<dyn crate::SessionModelCatalog>,
    sender: mpsc::Sender<Result<HandledAppServerRequest, AppServerConnectionError>>,
) {
    let catalog = match session {
        Some(session) => catalog_reader.read_models(session).await,
        None => Ok(Vec::new()),
    };
    let response = match catalog {
        Ok(catalog) => json!({"id":id,"result":render_model_list(&catalog)}),
        Err(error) => json!({"id":id,"error":{"code":match error {
            crate::SessionModelCatalogError::SessionNotFound => -32002,
            crate::SessionModelCatalogError::Unavailable => -32000,
        },"message":error.to_string()}}),
    };
    let _sent = sender
        .send(Ok(HandledAppServerRequest {
            binding_attempt: None,
            input_id: None,
            method: "model/list".into(),
            response,
            post_response_frames: Vec::new(),
            session_attachment: None,
        }))
        .await;
}

pub async fn serve_router_session_app_server_connection(
    stream: UnixStream,
    context: Arc<RouterSessionAppServerContext>,
) -> Result<(), AppServerConnectionError> {
    serve_router_session_app_server_connection_with_policy(
        stream,
        context,
        OwnProgramPolicy::for_current_build(),
        Arc::new(PeerVerificationTracker::new()),
    )
    .await
}

pub async fn serve_router_session_app_server_connection_with_policy(
    stream: UnixStream,
    context: Arc<RouterSessionAppServerContext>,
    own_program_policy: OwnProgramPolicy,
    peer_tracker: Arc<PeerVerificationTracker>,
) -> Result<(), AppServerConnectionError> {
    serve_app_server_connection(
        stream,
        context,
        own_program_policy,
        peer_tracker,
        true,
        #[cfg(test)]
        None,
    )
    .await
}

async fn serve_app_server_connection(
    stream: UnixStream,
    context: Arc<RouterSessionAppServerContext>,
    own_program_policy: OwnProgramPolicy,
    peer_tracker: Arc<PeerVerificationTracker>,
    verify_on_accept: bool,
    #[cfg(test)] model_dispatch: Option<mpsc::UnboundedSender<Value>>,
) -> Result<(), AppServerConnectionError> {
    if verify_on_accept
        && crate::verify_unix_socket_peer(
            stream.as_fd().try_clone_to_owned(),
            own_program_policy.clone(),
            &OwnProgram::APP_PROGRAMS,
            "router-sessions",
            &peer_tracker,
        )
        .await
        .is_none()
    {
        return Ok(());
    }
    let mut peer_fd_for_first_request = Some(stream.as_fd().try_clone_to_owned());
    let mut websocket = accept_async(stream).await?;
    let (event_sender, mut event_receiver) =
        mpsc::channel::<(SessionRef, Result<HubEvent, ()>)>(64);
    let (response_sender, mut response_receiver) =
        mpsc::channel::<Result<HandledAppServerRequest, AppServerConnectionError>>(32);
    let (turn_sender, mut turn_receiver) =
        mpsc::channel::<(Value, session_event_model::InputId)>(64);
    let mut event_tasks = JoinSet::new();
    let mut request_tasks = JoinSet::new();
    let turn_context = Arc::clone(&context);
    let turn_response_sender = response_sender.clone();
    request_tasks.spawn(async move {
        while let Some((request, input_id)) = turn_receiver.recv().await {
            let result = request_dispatch::handle_app_server_rpc_with_input(
                Arc::clone(&turn_context),
                request,
                input_id.clone(),
            )
            .await
            .map(|mut handled| {
                handled.input_id = Some(input_id);
                handled
            });
            if turn_response_sender.send(result).await.is_err() {
                break;
            }
        }
    });
    let mut attached_sessions = HashSet::new();
    let mut skill_bindings = skill_binding::NativeSkillBindings::default();
    let mut skill_subscriptions = HashMap::<PathBuf, AbortHandle>::new();
    let (skill_sender, mut skill_receiver) = mpsc::channel::<(PathBuf, SessionRef)>(64);
    let mut subscriptions = HashMap::<SessionRef, AbortHandle>::new();
    let mut delivered_sequences = HashMap::<SessionRef, (u64, u64)>::new();
    let mut forwarding = AppServerEventForwarding::new();
    loop {
        let frame = tokio::select! {
            incoming = websocket.next() => incoming,
            completed = event_tasks.join_next(), if !event_tasks.is_empty() => {
                let _completed = completed;
                continue;
            }
            completed = request_tasks.join_next(), if !request_tasks.is_empty() => {
                let _completed = completed;
                continue;
            }
            handled = response_receiver.recv() => {
                let Some(handled) = handled else { break; };
                let mut handled = handled?;
                if handled.response.get("error").is_some()
                    && let Some(input_id) = &handled.input_id
                { forwarding.user_receipts.refuse(input_id); }
                websocket.send(Message::Text(handled.response.to_string().into())).await?;
                for notification in handled.post_response_frames {
                    websocket.send(Message::Text(notification.to_string().into())).await?;
                }
                if let Some(attempt) = handled.binding_attempt {
                    let bound = skill_binding::bound_response(&handled.response, context.events.as_ref(), &context.endpoint).await;
                    if let Some(change) = skill_bindings.complete(attempt, bound) {
                        let cwd = change.cwd;
                        let watcher = change.watcher;
                        if let Some(previous) = skill_subscriptions.remove(&cwd) { previous.abort(); }
                        if let Some((session, mut receiver)) = watcher {
                            let sender = skill_sender.clone();
                            let watched_cwd = cwd.clone();
                            let task = event_tasks.spawn(async move {
                                while receiver.changed().await.is_ok() {
                                    if sender.send((watched_cwd.clone(), session.clone())).await.is_err() { break; }
                                }
                            });
                            skill_subscriptions.insert(cwd, task);
                        }
                        websocket.send(Message::Text(json!({"method":"skills/changed","params":{}}).to_string().into())).await?;
                    }
                }
                if matches!(handled.method.as_str(), "thread/start" | "thread/read" | "thread/resume")
                    && handled.response.get("result").is_some()
                    && let Some(thread_id) = handled.response.pointer("/result/thread/id").and_then(Value::as_str)
                {
                    let session = if let Some((session, _)) = &handled.session_attachment {
                        Some(session.clone())
                    } else {
                        context.events.sessions(context.endpoint.clone()).await
                            .map_err(|_| AppServerConnectionError::HubUnavailable)?
                            .into_iter()
                            .find(|summary| thread_alias(&summary.session) == thread_id)
                            .map(|summary| summary.session)
                    };
                    if let Some(session) = session
                        && attached_sessions.insert(session.clone())
                    {
                        if let Some(cwd) = handled.response.pointer("/result/thread/cwd").and_then(Value::as_str) {
                            forwarding.register_working_directory(session.clone(), PathBuf::from(cwd));
                        }
                        let attachment = if let Some((_, attachment)) = handled.session_attachment.take() {
                            attachment
                        } else {
                            context.events.attach(session.clone()).await
                                .map_err(|_| AppServerConnectionError::HubUnavailable)?
                        };
                        let (subscription, epoch, sequence) = attach_session_events(
                            session.clone(), attachment, &mut forwarding, &mut websocket,
                            &event_sender, &mut event_tasks, None,
                        ).await?;
                        delivered_sequences.insert(session.clone(), (epoch, sequence));
                        subscriptions.insert(session, subscription);
                    }
                }
                continue;
            }
            forwarded = event_receiver.recv(), if !attached_sessions.is_empty() => {
                let Some((session, event)) = forwarded else { break; };
                if event.as_ref().map_or(true, |event| matches!(&event.event, SessionEvent::ResyncRequired { .. })) {
                    if let Some(subscription) = subscriptions.remove(&session) {
                        subscription.abort();
                    }
                    attached_sessions.remove(&session);
                    forwarding.reset_session(&session);
                    match context.events.attach(session.clone()).await {
                        Ok(attachment) => {
                            let (subscription, epoch, sequence) = attach_session_events(
                                session.clone(), attachment, &mut forwarding, &mut websocket,
                                &event_sender, &mut event_tasks,
                                delivered_sequences.get(&session).copied(),
                            ).await?;
                            delivered_sequences.insert(session.clone(), (epoch, sequence));
                            attached_sessions.insert(session.clone());
                            subscriptions.insert(session, subscription);
                        }
                        Err(error) => {
                            tracing::warn!(session_id = session.session_id.as_str(), error_kind = ?error,
                                "provider TUI Session reattach unavailable");
                        }
                    }
                } else if let Ok(event) = event {
                    if let Some((_, sequence)) = delivered_sequences.get_mut(&session) {
                        *sequence = (*sequence).max(event.sequence);
                    }
                    for notification in forwarding.project(&session, &event) {
                        websocket.send(Message::Text(notification.to_string().into())).await?;
                        forwarding.user_receipts.delivered(&notification);
                    }
                }
                continue;
            }
            changed = skill_receiver.recv() => {
                let Some((cwd, session)) = changed else { break; };
                if skill_bindings.changed(&cwd, &session) {
                    websocket.send(Message::Text(json!({"method":"skills/changed","params":{}}).to_string().into())).await?;
                }
                continue;
            }
        };
        let Some(frame) = frame else {
            break;
        };
        let frame = frame?;
        if matches!(frame, Message::Close(_)) {
            break;
        }
        if let Some(peer_fd) = peer_fd_for_first_request.take()
            && crate::verify_unix_socket_peer(
                peer_fd,
                own_program_policy.clone(),
                &OwnProgram::APP_PROGRAMS,
                "router-sessions",
                &peer_tracker,
            )
            .await
            .is_none()
        {
            let _ = websocket.close(None).await;
            break;
        }
        let Message::Text(text) = frame else {
            continue;
        };
        let request: Value = serde_json::from_str(&text)?;
        if request.get("method").is_none() {
            continue;
        }
        if request.get("id").is_none() {
            continue;
        }
        if request.get("method").and_then(Value::as_str) == Some("model/list") {
            let id = request.get("id").cloned().unwrap_or(Value::Null);
            let session = skill_bindings.model_session().cloned();
            let catalog_reader = Arc::clone(&context.model_catalog);
            let sender = response_sender.clone();
            #[cfg(test)]
            let (observed_id, pending_workers) = (id.clone(), request_tasks.len());
            request_tasks.spawn(send_model_list_response(
                id,
                session,
                catalog_reader,
                sender,
            ));
            #[cfg(test)]
            if request_tasks.len() > pending_workers
                && let Some(dispatched) = &model_dispatch
            {
                let _fixture_gone = dispatched.send(observed_id);
            }
            continue;
        }
        if request.get("method").and_then(Value::as_str) == Some("skills/list") {
            let id = request.get("id").cloned().unwrap_or(Value::Null);
            let response = match skill_bindings.list(request.get("params").unwrap_or(&Value::Null))
            {
                Ok(result) => json!({"id":id,"result":result}),
                Err(()) => {
                    json!({"id":id,"error":{"code":-32602,"message":"invalid skills/list parameters"}})
                }
            };
            websocket
                .send(Message::Text(response.to_string().into()))
                .await?;
            continue;
        }
        if matches!(
            request.get("method").and_then(Value::as_str),
            Some(
                "turn/start"
                    | "turn/steer"
                    | "turn/interrupt"
                    | "thread/compact/start"
                    | "thread/settings/update"
            )
        ) {
            // Register before dispatch: provider events may arrive before the RPC reply.
            let input_id = session_event_model::InputId::generate();
            if matches!(
                request.get("method").and_then(Value::as_str),
                Some("turn/start" | "turn/steer")
            ) {
                forwarding
                    .user_receipts
                    .register(&request, input_id.clone());
            }
            match turn_sender.try_send((request, input_id)) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full((request, input_id))) => {
                    forwarding.user_receipts.refuse(&input_id);
                    websocket
                        .send(Message::Text(
                            json!({
                                "id": request.get("id").cloned().unwrap_or(Value::Null),
                                "error": {"code": -32000, "message": "Turn command queue is full"}
                            })
                            .to_string()
                            .into(),
                        ))
                        .await?;
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    return Err(AppServerConnectionError::RequestWorkerUnavailable);
                }
            }
            continue;
        }
        let request_context = Arc::clone(&context);
        let binding_attempt = matches!(
            request.get("method").and_then(Value::as_str),
            Some("thread/start" | "thread/resume")
        )
        .then(|| skill_bindings.begin());
        let response_sender = response_sender.clone();
        request_tasks.spawn(async move {
            let result =
                handle_app_server_rpc(request_context, request)
                    .await
                    .map(|mut handled| {
                        handled.binding_attempt = binding_attempt;
                        handled
                    });
            let _sent = response_sender.send(result).await;
        });
    }
    event_tasks.abort_all();
    request_tasks.abort_all();
    while event_tasks.join_next().await.is_some() {}
    while request_tasks.join_next().await.is_some() {}
    Ok(())
}

#[path = "native_request_dispatch.rs"]
mod request_dispatch;
use request_dispatch::handle_app_server_rpc;

async fn attach_session_events(
    session: SessionRef,
    attachment: SessionEventAttachment,
    forwarding: &mut AppServerEventForwarding,
    websocket: &mut tokio_tungstenite::WebSocketStream<UnixStream>,
    event_sender: &mpsc::Sender<(SessionRef, Result<HubEvent, ()>)>,
    event_tasks: &mut JoinSet<()>,
    replay_after: Option<(u64, u64)>,
) -> Result<(AbortHandle, u64, u64), AppServerConnectionError> {
    let epoch = attachment.epoch;
    let mut latest_sequence = 0;
    let mut initial_settings = None;
    for event in attachment.snapshot {
        latest_sequence = latest_sequence.max(event.sequence);
        for notification in forwarding.project(&session, &event) {
            if replay_after.is_none() && matches!(event.event, SessionEvent::SettingsChanged { .. })
            {
                // The new window needs current effort/model, including settings
                // omitted from the thread summary. Do not replay obsolete values.
                initial_settings = Some(notification);
                continue;
            }
            let missed_event = replay_after.is_some_and(|(previous_epoch, sequence)| {
                previous_epoch != epoch || event.sequence > sequence
            });
            if missed_event {
                websocket
                    .send(Message::Text(notification.to_string().into()))
                    .await?;
                forwarding.user_receipts.delivered(&notification);
            }
        }
    }
    if let Some(notification) = initial_settings {
        websocket
            .send(Message::Text(notification.to_string().into()))
            .await?;
    }
    let mut receiver = attachment.receiver;
    let sender = event_sender.clone();
    Ok((
        event_tasks.spawn(async move {
            loop {
                let event = receiver.recv().await.map_err(|_| ());
                let needs_reattach = event.as_ref().map_or(true, |event| {
                    matches!(&event.event, SessionEvent::ResyncRequired { .. })
                });
                if sender.send((session.clone(), event)).await.is_err() || needs_reattach {
                    break;
                }
            }
        }),
        epoch,
        latest_sequence,
    ))
}

#[path = "router_session_app_server_methods.rs"]
mod methods;
#[path = "native_skill_binding.rs"]
mod skill_binding;
#[cfg(test)]
#[path = "native_skill_binding_wire_test.rs"]
mod skill_binding_tests;
pub(crate) use methods::thread_alias;
use methods::{
    handle_app_server_request, handle_app_server_thread_request, handle_app_server_turn_request,
};

#[cfg(test)]
pub(crate) fn test_app_server_policy() -> OwnProgramPolicy {
    #[cfg(target_os = "macos")]
    {
        OwnProgramPolicy::pinned_test(vec![
            switchboard_local_peer_auth::PinnedTestProgram::current_process(OwnProgram::Gateway)
                .expect("test binary must be signed to pin Gateway"),
        ])
    }
    #[cfg(not(target_os = "macos"))]
    {
        OwnProgramPolicy::for_current_build()
    }
}

#[cfg(test)]
pub(crate) async fn serve_test_app_server_connection(
    stream: UnixStream,
    context: Arc<RouterSessionAppServerContext>,
) -> Result<(), AppServerConnectionError> {
    serve_router_session_app_server_connection_with_policy(
        stream,
        context,
        test_app_server_policy(),
        Arc::new(PeerVerificationTracker::new()),
    )
    .await
}

#[cfg(test)]
#[path = "router_session_app_server_peer_auth_test.rs"]
mod peer_auth_tests;

#[cfg(test)]
#[path = "router_session_app_server_blocking_test.rs"]
mod blocking_tests;
#[cfg(test)]
#[path = "router_session_app_server_compact_test.rs"]
mod compact_tests;
#[cfg(test)]
#[path = "router_session_app_server_cwd_filter_test.rs"]
mod cwd_filter_tests;
#[cfg(test)]
#[path = "router_session_app_server_cwd_test.rs"]
mod cwd_tests;
#[cfg(test)]
#[path = "router_session_app_server_hooks_test.rs"]
mod hooks_tests;
#[cfg(test)]
#[path = "router_session_app_server_mode_test.rs"]
mod mode_tests;
#[cfg(test)]
#[path = "router_session_app_server_model_test.rs"]
mod model_tests;
#[cfg(test)]
#[path = "router_session_app_server_order_test.rs"]
mod order_tests;
#[cfg(test)]
#[path = "native_provider_settings_test.rs"]
mod provider_settings_tests;
#[cfg(test)]
#[path = "router_session_app_server_reattach_test.rs"]
mod reattach_tests;
#[cfg(test)]
#[path = "router_session_app_server_test_support.rs"]
mod test_support;
#[cfg(test)]
#[path = "router_session_app_server_test.rs"]
mod tests;
#[cfg(test)]
#[path = "router_session_app_server_tui_test.rs"]
mod tui_tests;
#[cfg(test)]
#[path = "native_user_receipt_test.rs"]
mod user_receipt_tests;

#[cfg(test)]
#[path = "router_session_app_server_unsupported_test.rs"]
mod unsupported_tests;

#[cfg(test)]
#[path = "router_session_app_server_sync_test.rs"]
mod sync_tests;

#[cfg(test)]
#[path = "router_session_app_server_activity_test.rs"]
mod activity_tests;

#[cfg(test)]
#[path = "native_provider_service_tier_test.rs"]
mod service_tier_tests;

#[cfg(test)]
#[path = "router_session_app_server_node_tap_test.rs"]
mod node_tap_tests;

#[cfg(test)]
#[path = "router_session_app_server_connection_node_tap_test.rs"]
mod connection_node_tap_tests;
