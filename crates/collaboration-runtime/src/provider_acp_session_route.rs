//! ACP route for Router-owned provider Sessions on the shared connection shell.
use crate::provider_acp_content_translation::parse_prompt_content;
use crate::provider_acp_event_projection::{
    ObservedEventPosition, PromptEventStream, ProviderSessionObservers, stream_prompt,
};
use codex_acp_adapter::{
    AcpConnectionContext, AcpRouteFuture, AcpRouterChannels, AcpSchemaCatalog, AcpSessionRoute,
};
use collaboration_contracts::CommandFailure;
use collaboration_contracts::CreateSessionCommand;
use collaboration_contracts::PromptSessionCommand;
use collaboration_contracts::QueueInputCommand;
use collaboration_contracts::SessionCommandPort;
use collaboration_contracts::SessionEventHub;
use collaboration_contracts::SessionSettingsCommand;
use collaboration_contracts::SessionSteerOutcome;
use collaboration_contracts::SessionTargetCommand;
use collaboration_contracts::SteerSessionCommand;
use message_board::{Identity, SessionEndpointRef, SessionRef};
use router_clock::RuntimeClock;
use serde_json::{Value, json};
use session_event_model::session_profile_codec::ProfileElement;
use session_event_model::{CapabilityReport, SessionEvent, SessionState};

use std::{
    collections::{HashMap, VecDeque},
    io,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::task::JoinSet;

#[path = "provider_acp_session_restore.rs"]
mod restore;
use restore::{
    AcpRestoreMethod, AwaitingRestore, RESTORE_IN_PROGRESS, RestoreCompletion, RestoreRequest,
    STORE_ELAPSED, WaitingSessionFrame, reject_duplicate_load,
};

pub(crate) const STORE_BUDGET: Duration = Duration::from_secs(10);

pub struct ProviderAcpSessionRoute {
    endpoint: SessionEndpointRef,
    commands: Arc<dyn SessionCommandPort>,
    events: Arc<dyn SessionEventHub>,
    clock: Arc<dyn RuntimeClock>,
}

impl ProviderAcpSessionRoute {
    pub fn new(
        endpoint: SessionEndpointRef,
        commands: Arc<dyn SessionCommandPort>,
        events: Arc<dyn SessionEventHub>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            endpoint,
            commands,
            events,
            clock,
        }
    }
}

impl AcpSessionRoute for ProviderAcpSessionRoute {
    fn endpoint_id(&self) -> &str {
        self.endpoint.endpoint_id.as_str()
    }

    fn run(
        self: Box<Self>,
        router: AcpRouterChannels,
        context: AcpConnectionContext,
    ) -> AcpRouteFuture {
        let supports_state = context
            .client_profile
            .as_ref()
            .is_some_and(|profile| profile.supports(ProfileElement::State).is_ok());
        Box::pin(serve_provider_sessions(
            *self,
            router,
            context.actor,
            supports_state,
        ))
    }
}

pub(crate) fn response(id: Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":result})
}

pub(crate) fn failure(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

pub(crate) fn command_failure(id: Value, error: CommandFailure) -> Value {
    let code = match error.classification().as_ref() {
        CommandFailure::SessionNotFound => -32002,
        CommandFailure::Unsupported | CommandFailure::UnsupportedOperation { .. } => -32601,
        CommandFailure::UnauthorizedActor
        | CommandFailure::InvalidSetting { .. }
        | CommandFailure::UnsupportedContent(_) => -32602,
        _ => -32000,
    };
    if let CommandFailure::WorkspaceChoice {
        kind,
        allowed_count,
        ref message,
    } = error
    {
        return json!({"jsonrpc":"2.0","id":id,"error":{
            "code":code,"message":message,"data":{"kind":kind,"allowedCount":allowed_count,"hint":"codex-router session default-workspace show"}
        }});
    }
    if let Some(operation) = error.operation_failure() {
        use collaboration_protocol::ConversationOperationFailureKind as Kind;
        let data = match operation.kind {
            Kind::MachineOwnerNotMember
            | Kind::CrossWorkspaceDelegateDenied
            | Kind::CreatorNotAllowed
            | Kind::NoAllowedWorkspace
            | Kind::Ambiguous
            | Kind::DefaultNotAllowed
            | Kind::LegacySettingsSection => {
                json!({"kind":operation.kind,"effect":operation.effect})
            }
            _ => json!({"kind":operation.kind}),
        };
        return json!({"jsonrpc":"2.0","id":id,"error":{
            "code":code,"message":operation.message,"data":data
        }});
    }
    failure(id, code, &error.to_string())
}

/// A `session/prompt` to place in a session that is, or just became, busy.
struct PlacedPrompt {
    commands: Arc<dyn SessionCommandPort>,
    events: Arc<dyn SessionEventHub>,
    clock: Arc<dyn RuntimeClock>,
    output: codex_acp_adapter::AcpOutputSender,
    id: Value,
    session: SessionRef,
    content: Vec<session_event_model::PromptContent>,
    actor: Identity,
    attachment: collaboration_contracts::SessionEventAttachment,
    observed: tokio::sync::watch::Receiver<Option<ObservedEventPosition>>,
}

/// Steers or queues the prompt, then answers when the turn that took it ends.
async fn answer_by_placement(prompt: PlacedPrompt) {
    use crate::provider_acp_busy_prompt::{BusyPrompt, BusyPromptPlacement, place_busy_prompt};
    let PlacedPrompt {
        commands,
        events,
        clock,
        output,
        id,
        session,
        content,
        actor,
        attachment,
        observed,
    } = prompt;
    let placement = place_busy_prompt(BusyPrompt {
        commands: commands.as_ref(),
        session: session.clone(),
        content,
        actor,
        attachment: &attachment,
    })
    .await;
    let frame = match placement {
        BusyPromptPlacement::InTurn { turn_id } => {
            stream_prompt(PromptEventStream {
                output,
                id,
                turn_id,
                events: events.as_ref(),
                clock: clock.as_ref(),
                session,
                attachment,
                observed,
            })
            .await;
            return;
        }
        BusyPromptPlacement::Refused(error) => command_failure(id, error),
        BusyPromptPlacement::SteerFailed { reason } => failure(id, -32000, &reason),
        BusyPromptPlacement::NotSent { reason } => {
            failure(id, -32000, &format!("not sent: {reason}"))
        }
    };
    let _sent = output.send(frame).await;
}

fn named_session(params: &Value, endpoint: &SessionEndpointRef) -> Result<SessionRef, ()> {
    if let Some(reference) = params.pointer("/_meta/router/sessionRef") {
        let session: SessionRef = serde_json::from_value(reference.clone()).map_err(|_| ())?;
        return (session.endpoint == *endpoint).then_some(session).ok_or(());
    }
    let session_id = params.get("sessionId").and_then(Value::as_str).ok_or(())?;
    serde_json::from_value(json!({"endpoint":endpoint,"sessionId":session_id})).map_err(|_| ())
}

async fn session_result(
    events: &dyn SessionEventHub,
    session: &SessionRef,
    capabilities: CapabilityReport,
    history_unavailable: bool,
) -> Result<Value, ()> {
    let summary = events
        .sessions(session.endpoint.clone())
        .await
        .map_err(|_| ())?
        .into_iter()
        .find(|summary| summary.session == *session)
        .ok_or(())?;
    Ok(json!({
        "sessionId":session.session_id.as_str(),
        "_meta":{
            "router":{"sessionRef":session,"approver":summary.approver},
            "sessionProfile":{"capabilities":capabilities,"historyUnavailable":history_unavailable}
        }
    }))
}

async fn current_turn_id(events: &dyn SessionEventHub, session: SessionRef) -> Option<String> {
    let attachment = events.attach(session).await.ok()?;
    attachment
        .snapshot
        .into_iter()
        .fold(None, |current, event| match event.event {
            SessionEvent::TurnStarted { turn_id, .. } => Some(turn_id),
            SessionEvent::TurnEnded { turn_id, .. } if current.as_deref() == Some(&turn_id) => None,
            _ => current,
        })
}

fn load_working_directory(
    schema: &mut AcpSchemaCatalog,
    params: &Value,
) -> Result<String, (i32, &'static str)> {
    if !schema
        .validate("LoadSessionRequest", params)
        .unwrap_or(false)
    {
        return Err((-32602, "Invalid session load parameters"));
    }
    params
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or((-32602, "Invalid session load parameters"))
}

fn targets_session(method: &str) -> bool {
    matches!(
        method,
        "session/load"
            | "session/resume"
            | "session/prompt"
            | "session/cancel"
            | "_session/steering"
            | "_session/queue/add"
            | "_session/queue/list"
            | "_session/queue/cancel"
    )
}

async fn list_sessions_result(
    id: Value,
    params: &Value,
    schema: &mut AcpSchemaCatalog,
    events: &dyn SessionEventHub,
    endpoint: SessionEndpointRef,
) -> Value {
    if !schema
        .validate("ListSessionsRequest", params)
        .unwrap_or(false)
    {
        return failure(id, -32602, "Invalid session list parameters");
    }
    match events.sessions(endpoint).await {
        Ok(summaries) => response(
            id,
            json!({
                "sessions":summaries.into_iter().map(|summary| json!({
                    "sessionId":summary.session.session_id.as_str(),
                    "cwd":summary.working_directory,
                    "title":summary.name,
                    "_meta":{"router":{"sessionRef":summary.session,"approver":summary.approver},
                        "sessionProfile":{"state":summary.state}}
                })).collect::<Vec<_>>()
            }),
        ),
        Err(_) => failure(id, -32000, "Session inventory unavailable"),
    }
}

async fn serve_provider_sessions(
    route: ProviderAcpSessionRoute,
    router: AcpRouterChannels,
    actor: Option<Identity>,
    supports_state: bool,
) -> io::Result<()> {
    let mut tasks = ProviderConnectionTasks {
        prompts: JoinSet::new(),
        restores: JoinSet::new(),
        observers: ProviderSessionObservers::new(
            Arc::clone(&route.events),
            router.output.clone(),
            supports_state,
        ),
    };
    let closed = router.closed.clone();
    let result = tokio::select! {
        biased;
        () = closed.cancelled() => Ok(()),
        result = serve_provider_requests(route, router, actor, &mut tasks) => result,
    };
    tokio::join!(
        tasks.restores.shutdown(),
        tasks.prompts.shutdown(),
        tasks.observers.tasks.shutdown()
    );
    result
}

struct ProviderConnectionTasks {
    prompts: JoinSet<()>,
    restores: JoinSet<RestoreCompletion>,
    observers: ProviderSessionObservers,
}

async fn serve_provider_requests(
    route: ProviderAcpSessionRoute,
    mut router: AcpRouterChannels,
    actor: Option<Identity>,
    tasks: &mut ProviderConnectionTasks,
) -> io::Result<()> {
    let mut schema = AcpSchemaCatalog::load().map_err(io::Error::other)?;
    let ProviderConnectionTasks {
        prompts,
        restores,
        observers,
    } = tasks;
    let mut awaiting_restore = HashMap::<SessionRef, AwaitingRestore>::new();
    let mut ready_frames = VecDeque::new();
    loop {
        let frame = match ready_frames.pop_front() {
            Some(WaitingSessionFrame::Command(frame)) => frame,
            Some(WaitingSessionFrame::RestoreRefusal {
                frame,
                code,
                message,
            })
            | Some(WaitingSessionFrame::DuplicateResume {
                frame,
                refusal: (code, message),
            }) => {
                if let Some(id) = frame.get("id").cloned() {
                    router.output.send(failure(id, code, message)).await?;
                }
                continue;
            }
            Some(WaitingSessionFrame::DuplicateLoad {
                frame,
                session,
                cwd,
                valid_refusal,
            }) => {
                if let Some(id) = frame.get("id").cloned() {
                    awaiting_restore.insert(
                        session.clone(),
                        AwaitingRestore {
                            frames: std::mem::take(&mut ready_frames),
                        },
                    );
                    let events = Arc::clone(&route.events);
                    let clock = Arc::clone(&route.clock);
                    restores.spawn(async move {
                        reject_duplicate_load(
                            events.as_ref(),
                            clock.as_ref(),
                            session,
                            id,
                            cwd,
                            valid_refusal,
                        )
                        .await
                    });
                }
                continue;
            }
            None => tokio::select! {
                completed = restores.join_next(), if !restores.is_empty() => {
                    let Some(Ok(completion)) = completed else {
                        return Err(io::Error::other("provider ACP restore task failed"));
                    };
                    let (session, reply, post_activation_elapsed) = match completion {
                        RestoreCompletion::Reply { session, reply } => (session, reply, false),
                        RestoreCompletion::Activated(request) => {
                            let include_history = request.method == AcpRestoreMethod::Load;
                            observers.detach(&request.session);
                            let prepare = observers.prepare_attachment(request.session.clone(), include_history);
                            let events = Arc::clone(&route.events);
                            let clock = Arc::clone(&route.clock);
                            restores.spawn(async move { request.reply(events.as_ref(), clock.as_ref(), prepare).await });
                            continue;
                        }
                        RestoreCompletion::Observed { session, reply, observation } => {
                            observers.install_attachment(session.clone(), *observation);
                            (session, reply, false)
                        }
                        RestoreCompletion::PostActivationElapsed { session, id } => {
                            (session, failure(id, STORE_ELAPSED.0, STORE_ELAPSED.1), true)
                        }
                    };
                    router.output.send(reply).await?;
                    if let Some(waiting) = awaiting_restore.remove(&session) {
                        ready_frames = waiting.ready_after(post_activation_elapsed);
                    }
                    continue;
                },
                completed = prompts.join_next(), if !prompts.is_empty() => {
                    if completed.is_some_and(|result| result.is_err()) {
                        return Err(io::Error::other("provider ACP prompt task failed"));
                    }
                    continue;
                },
                completed = observers.tasks.join_next(), if !observers.tasks.is_empty() => {
                    if completed.is_some_and(|result| result.is_err()) {
                        return Err(io::Error::other("provider ACP observer task failed"));
                    }
                    continue;
                },
                frame = router.input.recv() => match frame { Some(frame) => frame, None => break },
            },
        };
        let method = frame.get("method").and_then(Value::as_str).unwrap_or("");
        let params = frame.get("params").cloned().unwrap_or_else(|| json!({}));
        let id = frame.get("id").cloned();
        if frame.get("method").is_none() {
            continue;
        }
        if !awaiting_restore.is_empty()
            && targets_session(method)
            && let Ok(session) = named_session(&params, &route.endpoint)
            && let Some(waiting) = awaiting_restore.get_mut(&session)
        {
            let queued = match (id, AcpRestoreMethod::from_rpc(method)) {
                (Some(_), Some(AcpRestoreMethod::Load)) => {
                    match load_working_directory(&mut schema, &params) {
                        Ok(cwd) => WaitingSessionFrame::DuplicateLoad {
                            frame,
                            session,
                            cwd,
                            valid_refusal: RESTORE_IN_PROGRESS,
                        },
                        Err((code, message)) => WaitingSessionFrame::RestoreRefusal {
                            frame,
                            code,
                            message,
                        },
                    }
                }
                (Some(_), Some(AcpRestoreMethod::Resume)) => WaitingSessionFrame::DuplicateResume {
                    frame,
                    refusal: RESTORE_IN_PROGRESS,
                },
                _ => WaitingSessionFrame::Command(frame),
            };
            waiting.frames.push_back(queued);
            continue;
        }
        if method == "session/cancel" && id.is_none() {
            if let (Some(actor), Ok(session)) =
                (actor.clone(), named_session(&params, &route.endpoint))
            {
                let _cancelled = route
                    .commands
                    .cancel(collaboration_contracts::CancelSessionCommand {
                        turn: collaboration_contracts::CancelTurn::Current,
                        target: session,
                        actor,
                    })
                    .await;
            }
            continue;
        }
        let Some(id) = id else {
            continue;
        };
        if method == "session/list" {
            router
                .output
                .send(
                    list_sessions_result(
                        id,
                        &params,
                        &mut schema,
                        route.events.as_ref(),
                        route.endpoint.clone(),
                    )
                    .await,
                )
                .await?;
            continue;
        }
        let Some(actor) = actor.clone() else {
            router
                .output
                .send(failure(id, -32602, "ACP actor identity is required"))
                .await?;
            continue;
        };
        let result = match method {
            "session/new" => {
                if !schema
                    .validate("NewSessionRequest", &params)
                    .unwrap_or(false)
                {
                    failure(id, -32602, "Invalid session creation parameters")
                } else {
                    let cwd = params.get("cwd").and_then(Value::as_str).unwrap_or("");
                    if !PathBuf::from(cwd).is_absolute() {
                        failure(id, -32602, "Session working directory must be absolute")
                    } else {
                        match route
                            .commands
                            .create(CreateSessionCommand {
                                endpoint: route.endpoint.clone(),
                                working_directory: PathBuf::from(cwd),
                                // ACP session/new carries no mode, so this door
                                // asks for auto by name (D1 spec R1).
                                settings: SessionSettingsCommand {
                                    mode: Some(crate::AUTO_SESSION_MODE.into()),
                                    ..SessionSettingsCommand::default()
                                },
                                actor,
                            })
                            .await
                        {
                            Ok(session) => {
                                match observers.attach(session.clone(), false, false).await {
                                    Ok(report) => match session_result(
                                        route.events.as_ref(),
                                        &session,
                                        report,
                                        false,
                                    )
                                    .await
                                    {
                                        Ok(result) => response(id, result),
                                        Err(()) => {
                                            failure(id, -32000, "Session inventory unavailable")
                                        }
                                    },
                                    Err(()) => failure(id, -32000, "Session event hub unavailable"),
                                }
                            }
                            Err(error) => command_failure(id, error),
                        }
                    }
                }
            }
            method if let Some(restore_method) = AcpRestoreMethod::from_rpc(method) => {
                let Ok(session) = named_session(&params, &route.endpoint) else {
                    router
                        .output
                        .send(failure(id, -32602, "Invalid SessionRef"))
                        .await?;
                    continue;
                };
                let cwd = match restore_method {
                    AcpRestoreMethod::Load => match load_working_directory(&mut schema, &params) {
                        Ok(cwd) => Some(cwd),
                        Err((code, message)) => {
                            router.output.send(failure(id, code, message)).await?;
                            continue;
                        }
                    },
                    AcpRestoreMethod::Resume => None,
                };
                let request = RestoreRequest {
                    method: restore_method,
                    session: session.clone(),
                    id,
                    cwd,
                };
                awaiting_restore.insert(session, AwaitingRestore::default());
                let commands = Arc::clone(&route.commands);
                let events = Arc::clone(&route.events);
                let clock = Arc::clone(&route.clock);
                restores.spawn(async move {
                    request
                        .activate(commands.as_ref(), events.as_ref(), clock.as_ref(), actor)
                        .await
                });
                continue;
            }
            "session/prompt" => {
                match (
                    named_session(&params, &route.endpoint),
                    parse_prompt_content(&params),
                ) {
                    (Ok(session), Ok(content)) => {
                        if matches!(
                            route.events.state(session.clone()).await,
                            Ok(SessionState::Running | SessionState::RequiresAction { .. })
                        ) {
                            // A busy session steers or queues; it is never refused (D1 R12).
                            let (Ok(attachment), Some(observed)) = (
                                route.events.attach(session.clone()).await,
                                observers.observed_events.get(&session).cloned(),
                            ) else {
                                router
                                    .output
                                    .send(failure(id, -32000, "Session observer unavailable"))
                                    .await?;
                                continue;
                            };
                            prompts.spawn(answer_by_placement(PlacedPrompt {
                                commands: Arc::clone(&route.commands),
                                events: Arc::clone(&route.events),
                                clock: Arc::clone(&route.clock),
                                output: router.output.clone(),
                                id,
                                session,
                                content,
                                actor,
                                attachment,
                                observed,
                            }));
                            continue;
                        }
                        let attachment = route.events.attach(session.clone()).await;
                        match attachment {
                            Err(_) => failure(id, -32002, "Session not found"),
                            Ok(attachment) => {
                                let Some(observed) =
                                    observers.observed_events.get(&session).cloned()
                                else {
                                    router
                                        .output
                                        .send(failure(id, -32000, "Session observer unavailable"))
                                        .await?;
                                    continue;
                                };
                                let command = PromptSessionCommand {
                                    target: session.clone(),
                                    input_id: session_event_model::InputId::generate(),
                                    submission: session_event_model::ProviderSubmission::plain(
                                        content.clone(),
                                    ),
                                    actor: actor.clone(),
                                };
                                match route.commands.prompt(command).await {
                                    // A turn started after the idle read: place it as a
                                    // busy prompt, never refuse it as busy (D1 R12).
                                    Err(error)
                                        if matches!(
                                            error.classification().as_ref(),
                                            CommandFailure::Busy
                                        ) =>
                                    {
                                        let Ok(attachment) =
                                            route.events.attach(session.clone()).await
                                        else {
                                            router
                                                .output
                                                .send(failure(id, -32002, "Session not found"))
                                                .await?;
                                            continue;
                                        };
                                        prompts.spawn(answer_by_placement(PlacedPrompt {
                                            commands: Arc::clone(&route.commands),
                                            events: Arc::clone(&route.events),
                                            clock: Arc::clone(&route.clock),
                                            output: router.output.clone(),
                                            id,
                                            session,
                                            content,
                                            actor,
                                            attachment,
                                            observed,
                                        }));
                                        continue;
                                    }
                                    Err(error) => command_failure(id, error),
                                    Ok(turn) => {
                                        let output = router.output.clone();
                                        let events = Arc::clone(&route.events);
                                        let clock = Arc::clone(&route.clock);
                                        prompts.spawn(async move {
                                            stream_prompt(PromptEventStream {
                                                output,
                                                id,
                                                turn_id: turn.turn_id,
                                                events: events.as_ref(),
                                                clock: clock.as_ref(),
                                                session,
                                                attachment,
                                                observed,
                                            })
                                            .await;
                                        });
                                        continue;
                                    }
                                }
                            }
                        }
                    }
                    _ => failure(id, -32602, "Invalid Session prompt"),
                }
            }
            "_session/steering" => {
                match (
                    named_session(&params, &route.endpoint),
                    parse_prompt_content(&params),
                ) {
                    (Ok(session), Ok(content)) => {
                        match current_turn_id(route.events.as_ref(), session.clone()).await {
                            None => failure(id, -32000, "No running turn to steer"),
                            Some(expected_turn_id) => match route
                                .commands
                                .steer(SteerSessionCommand {
                                    target: session,
                                    input_id: session_event_model::InputId::generate(),
                                    expected_turn_id,
                                    intent: collaboration_contracts::SessionSteerIntent::Named,
                                    submission: session_event_model::ProviderSubmission::plain(
                                        content,
                                    ),
                                    actor,
                                })
                                .await
                            {
                                Ok(SessionSteerOutcome::Injected { turn_id }) => {
                                    response(id, json!({"outcome":"injected","turnId":turn_id}))
                                }
                                Ok(SessionSteerOutcome::StartedNewTurn { turn_id }) => response(
                                    id,
                                    json!({"outcome":"startedNewTurn","turnId":turn_id}),
                                ),
                                Ok(SessionSteerOutcome::PromptRequired) => {
                                    response(id, json!({"outcome":"promptRequired"}))
                                }
                                Ok(SessionSteerOutcome::Failed { reason }) => {
                                    response(id, json!({"outcome":"failed","reason":reason}))
                                }
                                Err(error)
                                    if matches!(
                                        error.classification().as_ref(),
                                        CommandFailure::NoActiveTurn
                                    ) =>
                                {
                                    response(id, json!({"outcome":"promptRequired"}))
                                }
                                Err(error)
                                    if matches!(
                                        error.classification().as_ref(),
                                        CommandFailure::TurnMismatch { .. }
                                    ) =>
                                {
                                    response(
                                        id,
                                        json!({"outcome":"failed","reason":"the turn you steered had already ended; send again"}),
                                    )
                                }
                                Err(error) => command_failure(id, error),
                            },
                        }
                    }
                    _ => failure(id, -32602, "Invalid steering request"),
                }
            }
            "_session/queue/add" => {
                match (
                    named_session(&params, &route.endpoint),
                    parse_prompt_content(&params),
                ) {
                    (Ok(session), Ok(content)) => match route
                        .commands
                        .queue_add(QueueInputCommand {
                            target: session,
                            submission: session_event_model::ProviderSubmission::plain(content),
                            actor,
                        })
                        .await
                    {
                        Ok(queued) => response(
                            id,
                            json!({"inputId":queued.input_id,"position":queued.position}),
                        ),
                        Err(error) => command_failure(id, error),
                    },
                    _ => failure(id, -32602, "Invalid queued input"),
                }
            }
            "_session/queue/list" => match named_session(&params, &route.endpoint) {
                Ok(session) => match route
                    .commands
                    .queue_list(SessionTargetCommand {
                        target: session,
                        actor,
                    })
                    .await
                {
                    Ok(items) => response(
                        id,
                        json!({"items":items.into_iter().map(|item| json!({
                        "inputId":item.input_id,"position":item.position,"preview":item.preview
                    })).collect::<Vec<_>>()}),
                    ),
                    Err(error) => command_failure(id, error),
                },
                Err(()) => failure(id, -32602, "Invalid SessionRef"),
            },
            "_session/queue/cancel" => match (
                named_session(&params, &route.endpoint),
                params.get("inputId").and_then(Value::as_str),
            ) {
                (Ok(session), Some(input_id)) => match route
                    .commands
                    .queue_cancel(
                        SessionTargetCommand {
                            target: session,
                            actor,
                        },
                        input_id.to_owned(),
                    )
                    .await
                {
                    Ok(()) => response(id, json!({"cancelled":true})),
                    Err(error) => command_failure(id, error),
                },
                _ => failure(id, -32602, "Invalid queue cancellation"),
            },
            _ => failure(id, -32601, "ACP method not supported"),
        };
        router.output.send(result).await?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "provider_acp_session_route_test.rs"]
mod tests;

#[cfg(test)]
#[path = "provider_acp_session_route_node_tap_test.rs"]
mod node_tap_tests;
