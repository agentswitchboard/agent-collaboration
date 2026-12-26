//! One connector call from the program's request to its answer.

use collaboration_protocol::SessionRef;
use futures_util::{Stream, future::BoxFuture, stream};
use router_clock::RuntimeClock;
use serde_json::{Map, Value};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{
    ConnectorMethod, ConnectorPortal, ConnectorSession, ConnectorSessions, MachineAccessTokens,
    PortalAnswer, PortalExchange, PortalRequest, ProgramRequest, SessionConnectorTokens,
    SessionUnavailable,
    agent_answers::CallFailure,
    token_cache::{DEFAULT_RETRY, LONGEST_RETRY, REPEATS, SessionToken, SessionTokens},
    tool_catalog::ToolCatalog,
};

/// How long a call waits for a session that is still starting, or for a link that is away.
const REGISTRATION_WAIT: Duration = Duration::from_secs(10);
/// Progress the program has not read yet holds the Portal's next one back.
const UNREAD_PROGRESS: usize = 16;

pub struct ConnectorRelayPorts {
    pub sessions: Arc<dyn ConnectorSessions>,
    pub machine_tokens: Arc<dyn MachineAccessTokens>,
    pub session_tokens: Arc<dyn SessionConnectorTokens>,
    pub portal: Arc<dyn ConnectorPortal>,
    pub clock: Arc<dyn RuntimeClock>,
}

/// The program's session, or `None` when its start was given up.
pub type CallingSession = BoxFuture<'static, Option<SessionRef>>;

/// Any number of progress notifications, then the one response.
pub type RelayedMessages = std::pin::Pin<Box<dyn Stream<Item = Value> + Send>>;

/// The Router's one relay. Clones share its tokens and its queue.
#[derive(Clone)]
pub struct ConnectorRelay(Arc<Relay>);

struct Relay {
    sessions: Arc<dyn ConnectorSessions>,
    portal: Arc<dyn ConnectorPortal>,
    clock: Arc<dyn RuntimeClock>,
    tokens: SessionTokens,
    catalog: ToolCatalog,
}

impl ConnectorRelay {
    #[must_use]
    pub fn new(ports: ConnectorRelayPorts) -> Self {
        Self(Arc::new(Relay {
            sessions: ports.sessions,
            portal: ports.portal,
            tokens: SessionTokens::new(
                ports.machine_tokens,
                ports.session_tokens,
                ports.clock.clone(),
            ),
            clock: ports.clock,
            catalog: ToolCatalog::default(),
        }))
    }

    /// Answers `tools/list` at once, with nothing asked of anyone.
    #[must_use]
    pub fn list_tools(&self, request: &ProgramRequest) -> Value {
        request.answer(self.0.catalog.list())
    }

    /// Runs one call. Dropping the stream closes the request at the Portal; when `stopping` is
    /// cancelled, the program reads what is known by then.
    #[must_use]
    pub fn call(
        &self,
        caller: CallingSession,
        request: ProgramRequest,
        stopping: CancellationToken,
    ) -> RelayedMessages {
        let relay = self.0.clone();
        let (progress, received) = mpsc::channel(UNREAD_PROGRESS);
        let request = Arc::new(request);
        let called = request.clone();
        let exchange: BoxFuture<'static, Value> = Box::pin(async move {
            let sent = AtomicBool::new(false);
            let answer = tokio::select! {
                biased;
                answer = relay.call(caller, &called, progress, &sent) => answer,
                () = stopping.cancelled() => Err(if sent.load(Ordering::Relaxed) {
                    CallFailure::OutcomeUnknown
                } else {
                    CallFailure::Session(SessionUnavailable::RouterStopping)
                }),
            };
            let answer = answer
                .map(|PortalAnswer(answer)| answer)
                .unwrap_or_else(|failure| failure.answer(&called));
            called.answer(answer)
        });
        Box::pin(stream::unfold(
            Messages::Running {
                exchange,
                received,
                request,
            },
            Messages::next,
        ))
    }

    #[cfg(test)]
    pub(crate) fn held_tokens(&self) -> usize {
        self.0.tokens.owners().len()
    }

    /// Throws tokens away as soon as their session, run or enrollment is over. Runs until its
    /// owner drops it.
    pub async fn discard_tokens_of_ended_sessions(&self) {
        let mut changes = self.0.sessions.changes().await;
        loop {
            changes.changed().await;
            for (owner, held) in self.0.tokens.owners() {
                let over = match self.0.sessions.find(&owner).await {
                    Ok(session) => session != held,
                    Err(reason) => reason.is_over(),
                };
                if over {
                    self.0.tokens.discard(&held);
                }
            }
        }
    }
}

enum Messages {
    Running {
        exchange: BoxFuture<'static, Value>,
        received: mpsc::Receiver<Value>,
        request: Arc<ProgramRequest>,
    },
    Answered {
        received: mpsc::Receiver<Value>,
        request: Arc<ProgramRequest>,
        answer: Value,
    },
    Ended,
}

impl Messages {
    async fn next(mut self) -> Option<(Value, Self)> {
        loop {
            self = match self {
                Self::Running {
                    mut exchange,
                    mut received,
                    request,
                } => tokio::select! {
                    biased;
                    Some(notification) = received.recv() => {
                        let running = Self::Running { exchange, received, request: request.clone() };
                        match request.progress(notification) {
                            Some(notification) => return Some((notification, running)),
                            None => running,
                        }
                    }
                    answer = &mut exchange => Self::Answered { received, request, answer },
                },
                // What came before the answer is told before it.
                Self::Answered {
                    mut received,
                    request,
                    answer,
                } => match received.try_recv() {
                    Ok(notification) => {
                        let answered = Self::Answered {
                            received,
                            request: request.clone(),
                            answer,
                        };
                        match request.progress(notification) {
                            Some(notification) => return Some((notification, answered)),
                            None => answered,
                        }
                    }
                    Err(_) => return Some((answer, Self::Ended)),
                },
                Self::Ended => return None,
            };
        }
    }
}

impl Relay {
    async fn call(
        self: &Arc<Self>,
        caller: CallingSession,
        request: &ProgramRequest,
        progress: mpsc::Sender<Value>,
        sent: &AtomicBool,
    ) -> Result<PortalAnswer, CallFailure> {
        let (owner, mut session) = self.registered(caller).await?;
        let mut refused = None;
        let mut repeats = 0;
        loop {
            let token = self.tokens.token(&owner, &session, refused).await;
            // The token was waited for. It is used only if the session is still the same one.
            let standing = self
                .linked(&owner)
                .await
                .inspect_err(|reason| {
                    if reason.is_over() {
                        self.tokens.discard(&session);
                    }
                })
                .map_err(CallFailure::Session)?;
            if standing != session {
                self.tokens.discard(&session);
                session = standing;
                continue;
            }
            let token = token.map_err(CallFailure::Token)?;
            self.read_catalog(&token);
            let outgoing = PortalRequest {
                url: &token.portal_url,
                token: &token.text,
                request,
            };
            sent.store(true, Ordering::Relaxed);
            let exchange = self.portal.exchange(outgoing, progress.clone()).await;
            // Every ending that leads to another turn says that no tool was reached.
            sent.store(false, Ordering::Relaxed);
            let retry_after = match exchange {
                PortalExchange::Answered(answer) => return Ok(answer),
                PortalExchange::CallerRefused if refused.is_none() => {
                    refused = Some(token.serial);
                    continue;
                }
                PortalExchange::CallerRefused => {
                    self.tokens.forget(token.serial);
                    return Err(CallFailure::NotPermitted);
                }
                PortalExchange::RequestRefused { status } => {
                    return Err(CallFailure::PortalRefusedForm { status });
                }
                PortalExchange::AnswerLost => return Err(CallFailure::OutcomeUnknown),
                PortalExchange::NotSent => DEFAULT_RETRY,
                PortalExchange::Busy { retry_after } => retry_after.unwrap_or(DEFAULT_RETRY),
            };
            if repeats == REPEATS || retry_after > LONGEST_RETRY {
                return Err(CallFailure::PortalUnreachable { retry_after });
            }
            repeats += 1;
            self.clock.sleep_for(retry_after).await;
        }
    }

    /// Who is calling, once the session has an id and Central has registered it.
    async fn registered(
        &self,
        caller: CallingSession,
    ) -> Result<(SessionRef, ConnectorSession), CallFailure> {
        let mut missing = SessionUnavailable::NotRegistered;
        let waited = router_clock::timeout(self.clock.as_ref(), REGISTRATION_WAIT, async {
            let owner = caller.await.ok_or(CallFailure::SessionRefused)?;
            let session = self
                .found(
                    &owner,
                    &[
                        SessionUnavailable::NotRegistered,
                        SessionUnavailable::CentralNotConnected,
                    ],
                    &mut missing,
                )
                .await
                .map_err(CallFailure::Session)?;
            Ok((owner, session))
        })
        .await;
        waited.unwrap_or(Err(CallFailure::Session(missing)))
    }

    /// Who the session is now. Nothing was sent yet, so a link that is away for a moment ends no
    /// call; it is waited for as at the call's start.
    async fn linked(&self, owner: &SessionRef) -> Result<ConnectorSession, SessionUnavailable> {
        let away = SessionUnavailable::CentralNotConnected;
        let mut missing = away;
        router_clock::timeout(
            self.clock.as_ref(),
            REGISTRATION_WAIT,
            self.found(owner, &[away], &mut missing),
        )
        .await
        .unwrap_or(Err(away))
    }

    /// The session, once no reason in `passing` stands in its way; `missing` is the last of them.
    async fn found(
        &self,
        owner: &SessionRef,
        passing: &[SessionUnavailable],
        missing: &mut SessionUnavailable,
    ) -> Result<ConnectorSession, SessionUnavailable> {
        let mut changes = self.sessions.changes().await;
        loop {
            match self.sessions.find(owner).await {
                Err(reason) if passing.contains(&reason) => *missing = reason,
                found => return found,
            }
            changes.changed().await;
        }
    }

    /// The first token a call needed also reads the Portal's own list, beside the call.
    fn read_catalog(self: &Arc<Self>, token: &Arc<SessionToken>) {
        self.catalog.read_once(|| {
            let (relay, token) = (Arc::downgrade(self), token.clone());
            let portal = self.portal.clone();
            tokio::spawn(async move {
                let request = ProgramRequest {
                    id: Value::from(1),
                    method: ConnectorMethod::ListTools,
                    params: Map::new(),
                    progress_token: None,
                };
                let (progress, _nobody_listens) = mpsc::channel(1);
                let listed = portal
                    .exchange(
                        PortalRequest {
                            url: &token.portal_url,
                            token: &token.text,
                            request: &request,
                        },
                        progress,
                    )
                    .await;
                if let (PortalExchange::Answered(answer), Some(relay)) = (listed, relay.upgrade()) {
                    relay.catalog.learn(answer);
                }
            })
        });
    }
}

#[cfg(test)]
#[path = "connector_relay_test.rs"]
mod tests;
