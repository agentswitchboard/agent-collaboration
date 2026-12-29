//! Codex route admission scoped to active Codex Sessions, not the ACP socket.
use crate::codex_connection_servers::{ConnectionServers, unavailable};
use crate::{
    AcpConnectionContext, AcpConnectionInputs, AcpFrontendClose, AcpRouteFuture, AcpRouterChannels,
    AcpSessionRoute, QueuedAcpFrame,
};
use collaboration_protocol::UuidIdentity;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    future::Future,
    io,
    pin::Pin,
    sync::Arc,
};
use tokio::task::JoinSet;

/// The Host knows which Codex server has a session and admits the connection to it.
pub trait CodexAdmissionSource: Send + Sync {
    /// The server of this session, or the shared one for a call without a session. A server
    /// that is stopped is started first, so this can take as long as that needs.
    fn acquire<'a>(
        &'a self,
        session: Option<&'a str>,
    ) -> Pin<Box<dyn Future<Output = io::Result<AcpConnectionInputs>> + Send + 'a>>;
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

/// How many frames of one session wait for its server. Held frames count against the byte
/// budget of the whole connection, so one session must not use it up for the others.
const HELD_FRAMES: usize = 64;

type Acquired = (
    Option<String>,
    QueuedAcpFrame,
    io::Result<AcpConnectionInputs>,
);

/// What waits for a server that is being acquired: one session, or the calls without one.
#[derive(Default)]
struct Waiting {
    /// Later frames of the same session, in the order they came.
    held: Vec<QueuedAcpFrame>,
}

async fn serve_lazy_codex_sessions(
    mut router: AcpRouterChannels,
    admission: Arc<dyn CodexAdmissionSource>,
    service_id: UuidIdentity,
    frontend_close: AcpFrontendClose,
) -> io::Result<()> {
    let (mut servers, mut events) = ConnectionServers::new(
        router.output.clone(),
        router.closed.clone(),
        service_id,
        admission.turn_observer(),
        &frontend_close,
    );
    // A server may have to start first. Each acquisition runs beside the connection, so
    // the other sessions go on, and only frames of the waiting session are held.
    let mut acquiring = JoinSet::<Acquired>::new();
    let mut waiting = BTreeMap::<Option<String>, Waiting>::new();
    let mut released = VecDeque::<QueuedAcpFrame>::new();
    loop {
        let frame = if let Some(frame) = released.pop_front() {
            frame
        } else {
            tokio::select! {
                _ = router.closed.cancelled() => break,
                event = events.recv() => {
                    let Some(event) = event else { break; };
                    servers.receive(event).await?;
                    continue;
                }
                acquired = acquiring.join_next(), if !acquiring.is_empty() => {
                    let Some(Ok((session, frame, inputs))) = acquired else {
                        return Err(io::Error::other("Codex server acquisition failed"));
                    };
                    match inputs {
                        Ok(inputs) => {
                            let server = servers.open(inputs, session.is_none());
                            let load = session.as_deref();
                            servers.send(server, (*frame).clone(), load).await?;
                        }
                        Err(error) => {
                            let id = frame.get("id").cloned();
                            let reason = format!("Codex backend unavailable: {error}");
                            servers.refuse(id, &reason).await?;
                        }
                    }
                    if let Some(waited) = waiting.remove(&session) {
                        released.extend(waited.held);
                    }
                    continue;
                }
                frame = router.input.recv() => {
                    let Some(frame) = frame else { break; };
                    frame
                }
            }
        };
        servers.end_retired().await?;
        let method = frame.get("method").and_then(Value::as_str).unwrap_or("");
        let method = method.to_owned();
        let id = frame.get("id").cloned();
        let session = frame
            .pointer("/params/sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if let Some(waited) = waiting.get_mut(&session) {
            // A cancel is always kept: it ends work and has no reply that could refuse it.
            if waited.held.len() < HELD_FRAMES || id.is_none() {
                waited.held.push(frame);
            } else {
                servers
                    .refuse(
                        id,
                        "Too many calls wait for this Codex session; send it again",
                    )
                    .await?;
            }
            continue;
        }
        if let Some(refusal) = refused_by_access(admission.as_ref(), &frame).await {
            if let Some(reply) = refusal {
                router.output.send(reply).await?;
            }
            continue;
        }
        let loads = matches!(method.as_str(), "session/load" | "session/resume");
        let admits = loads || matches!(method.as_str(), "session/new" | "session/list");
        if !admits
            && session
                .as_deref()
                .is_some_and(|id| servers.lost_session(id))
        {
            servers
                .refuse(id, "Codex session generation retired")
                .await?;
            continue;
        }
        let known = match session.as_deref() {
            Some(session) if loads => servers.of_session(session),
            // A session this connection never opened: whichever server runs refuses it.
            Some(session) => servers.of_session(session).or_else(|| servers.any()),
            None => servers.shared(),
        };
        if let Some(server) = known {
            servers.send(server, (*frame).clone(), None).await?;
        } else if admits {
            let wanted = session.filter(|_| loads);
            waiting.insert(wanted.clone(), Waiting::default());
            let admission = Arc::clone(&admission);
            acquiring.spawn(async move {
                let inputs = admission.acquire(wanted.as_deref()).await;
                (wanted, frame, inputs)
            });
        } else {
            servers.refuse(id, "Codex session unavailable").await?;
        }
    }
    servers.close(&frontend_close).await;
    Ok(())
}

/// The refusal of a call that the session's own state or credentials do not allow. The inner
/// `None` is a notification, which has no reply.
async fn refused_by_access(
    admission: &dyn CodexAdmissionSource,
    frame: &Value,
) -> Option<Option<Value>> {
    let access = admission.managed_access()?;
    let method = frame.get("method").and_then(Value::as_str).unwrap_or("");
    let id = frame.get("id").cloned();
    if method == "session/new" {
        return Some(id.map(|id| {
            let operation = frame
                .pointer("/params/_meta/codexRouter/operationId")
                .and_then(Value::as_str)
                .and_then(|raw| {
                    collaboration_protocol::OperationId::try_from(raw.to_owned()).ok()
                });
            match operation {
                Some(operation) => {
                    let refusal = access.refuse_unproven(operation);
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":refusal.message,"data":refusal}})
                }
                None => unavailable(id, "Create requires a UUIDv7 operation ID"),
            }
        }));
    }
    let session = frame.pointer("/params/sessionId").and_then(Value::as_str)?;
    if matches!(method, "session/load" | "session/resume" | "session/prompt")
        && let Err(kind) = access.require_open(session).await
    {
        use collaboration_protocol::ConversationOperationFailureKind as Kind;
        let message = match kind {
            Kind::SessionClosed => "session closed — reopen explicitly before loading or prompting",
            Kind::SessionArchived => "session archived",
            _ => "Codex session state unavailable",
        };
        return Some(id.map(|id| {
            json!({"jsonrpc":"2.0","id":id,"error":{
                "code":-32000,"message":message,"data":{"kind":kind,"stage":"admission","effect":"none","message":message}
            }})
        }));
    }
    if matches!(method, "session/load" | "session/resume") && access.restore(session).await.is_err()
    {
        return Some(id.map(|id| unavailable(id, "Codex session credentials unavailable")));
    }
    None
}
