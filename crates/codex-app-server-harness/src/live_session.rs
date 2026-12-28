//! One task owns a connection until the generation retires.
use super::{
    Arc, CodexScope, CodexServerRequest, Connection, Failure, HarnessRequestPayloads, HeldThread,
    History, OwnerApprovalBindings, ProviderAuthStatus, SessionLifecyclePort, Value, Work, items,
    json, mpsc,
};
use crate::machines::{LinkEvent, LinkState, TurnEvent, TurnState};
use std::{collections::HashSet, time::Duration};
use switchboard_harness_contracts::{
    HarnessOwnerEvents, LifecycleFact, ObservedRunActivity, RequestPolicy, SessionObservation,
    StreamTurn, TransportRun,
};
use vendor_protocol::codex::ThreadUnsubscribeParams;

pub(crate) struct Reader<P: HarnessRequestPayloads> {
    pub(crate) requests: crate::reply_slots::Requests,
    initialized: bool,
    pub(crate) items: items::ItemStream,
    pub(crate) prompt: Option<crate::turn_work::PendingPrompt>,
    pub(crate) run: TransportRun,
    pub(crate) held: HeldThread,
    pub(crate) approvals: OwnerApprovalBindings<P, CodexScope>,
    pub(crate) policy: Arc<dyn RequestPolicy<P>>,
    pub(crate) events: SessionLifecyclePort,
    pub(crate) turn: TurnState,
    pub(crate) native: Option<String>,
    pub(crate) finished: HashSet<String>,
    pub(crate) link: LinkState,
    pub(crate) materialized: bool,
}
impl<P: HarnessRequestPayloads> Reader<P> {
    pub fn new(
        run: TransportRun,
        held: HeldThread,
        events: SessionLifecyclePort,
        approvals: OwnerApprovalBindings<P, CodexScope>,
        policy: Arc<dyn RequestPolicy<P>>,
    ) -> Self {
        let materialized = !held.history.turns.is_empty();
        Self {
            requests: crate::reply_slots::Requests::default(),
            initialized: false,
            items: items::ItemStream::default(),
            prompt: None,
            run,
            held,
            events,
            approvals,
            policy,
            turn: TurnState::Idle,
            native: None,
            finished: HashSet::new(),
            link: LinkState::Connected,
            materialized,
        }
    }
    pub async fn unsubscribe(&mut self) {
        let id = self.held.session.0.clone();
        let link = &mut self.held.connection;
        let unsubscribe = json!({
            "id":(link.inputs.next_id)().to_string(),
            "method":<ThreadUnsubscribeParams as vendor_protocol::codex::CodexRequest>::METHOD,
            "params":{"threadId":id}
        });
        let _sent = link.send(unsubscribe).await;
    }
    async fn repair(&mut self) -> Result<History, Failure> {
        self.link.advance(LinkEvent::Cut);
        let inputs = self.held.connection.inputs.clone();
        let clock = inputs.clock.clone();
        let mut delay = Duration::from_millis(100);
        let deadline = clock.monotonic_now().after(Duration::from_secs(10));
        loop {
            if !self.materialized {
                return Err(Failure::NotFound);
            }
            if !self.held.connection.server.liveness.is_alive() {
                self.link.advance(LinkEvent::Gone);
                return Err(Failure::Lost);
            }
            self.link.advance(LinkEvent::Alive);
            let attempt = async {
                clock.sleep_for(delay).await;
                let mut next = Connection::open(
                    inputs.clone(),
                    CodexServerRequest::Existing(self.held.session.clone()),
                )
                .await?;
                if !self.held.connection.server.liveness.is_alive()
                    || self.held.connection.server.socket_path != next.server.socket_path
                {
                    return Err(Failure::Lost);
                }
                self.link.advance(LinkEvent::Opened);
                next.resume(&self.held.session, self.held.params.clone())
                    .await?;
                let history = next.history(&self.held.session.0).await?;
                self.held.connection = next;
                Ok(history)
            };
            match router_clock::timeout_at(clock.as_ref(), deadline, attempt).await {
                Ok(Ok(history)) => {
                    self.link.advance(LinkEvent::Loaded);
                    return Ok(history);
                }
                Ok(Err(error @ (Failure::NotFound | Failure::LiveElsewhere))) => return Err(error),
                Err(_) => {
                    self.link.advance(LinkEvent::Gone);
                    return Err(Failure::Lost);
                }
                Ok(Err(_)) => {
                    self.link.advance(LinkEvent::Failed);
                    delay = (delay * 2).min(Duration::from_secs(2));
                }
            }
        }
    }
    async fn activity(&mut self, activity: ObservedRunActivity) -> Result<(), Failure> {
        self.events
            .send(LifecycleFact::ObservedActivity {
                run: self.run.generation,
                activity,
            })
            .await
            .map_err(|_| Failure::Lost)
    }
    async fn flush(
        &mut self,
        turn_id: Option<&str>,
        facts: Vec<session_event_model::TypedItemFact>,
    ) -> Result<(), Failure> {
        if facts.is_empty() {
            return Ok(());
        }
        let target = self
            .prompt
            .as_ref()
            .filter(|_| self.native.is_some() && self.native.as_deref() == turn_id)
            .map(|p| p.turn);
        self.events
            .send(LifecycleFact::StreamFlush {
                run: self.run.generation,
                turn: StreamTurn::Observed(target),
                observations: facts.into_iter().map(SessionObservation::Item).collect(),
            })
            .await
            .map_err(|_| Failure::Lost)
    }
    async fn observe(&mut self, frame: Value) -> Result<(), Failure> {
        if frame.get("id").is_some() && frame.get("method").is_some() {
            return self.server_request(frame).await;
        }
        let params = frame.get("params").unwrap_or(&Value::Null);
        if params["threadId"] != self.held.session.0 {
            return Ok(());
        }
        match frame.get("method").unwrap_or(&Value::Null).as_str() {
            Some("serverRequest/resolved") => self.resolved(&params["requestId"]),
            Some("turn/started") => {
                let id = params
                    .pointer("/turn/id")
                    .unwrap_or(&Value::Null)
                    .as_str()
                    .ok_or(Failure::Invalid)?;
                if self.finished.contains(id) || self.native.as_deref() == Some(id) {
                    return Ok(());
                }
                self.materialized = true;
                if self.turn.advance(TurnEvent::Other) {
                    self.native = Some(id.into());
                    self.activity(ObservedRunActivity::Running).await?
                }
            }
            Some("turn/completed") => {
                let id = params
                    .pointer("/turn/id")
                    .unwrap_or(&Value::Null)
                    .as_str()
                    .ok_or(Failure::Invalid)?;
                if self.native.as_deref() == Some(id) && self.turn.advance(TurnEvent::End) {
                    self.finished.insert(id.into());
                    self.native = None;
                    if self.prompt.is_some() {
                        self.complete(&params["turn"])
                    } else {
                        self.activity(ObservedRunActivity::Idle).await?
                    }
                }
            }
            Some(method) => {
                if method == "item/completed"
                    && params.pointer("/item/type").unwrap_or(&Value::Null) == "agentMessage"
                    && params["turnId"].as_str() == self.native.as_deref()
                    && let Some(p) = &mut self.prompt
                {
                    p.response = params
                        .pointer("/item/text")
                        .unwrap_or(&Value::Null)
                        .as_str()
                        .unwrap_or_default()
                        .into();
                }
                let facts = self.items.observe(method, params);
                self.flush(params["turnId"].as_str(), facts).await?;
            }
            None => {}
        }
        Ok(())
    }
    async fn reconcile(&mut self, history: History) -> Result<(), Failure> {
        if let Some(native) = self.native.as_deref()
            && !history.turns.iter().any(|row| row["id"] == native)
        {
            // A partial snapshot cannot prove a still-running or completed turn.
            return Err(Failure::Invalid);
        }
        self.recover_prompt(&history);
        for row in &history.items {
            let done = row.pointer("/item/status").unwrap_or(&Value::Null) != "inProgress"
                && (!row["completedAtMs"].is_null()
                    || row.pointer("/item/type").unwrap_or(&Value::Null) == "userMessage"
                    || history
                        .turns
                        .iter()
                        .any(|t| t["id"] == row["turnId"] && t["status"] != "inProgress"));
            let facts = self.items.update(&row["item"], done);
            if self.link == LinkState::Connected && self.initialized {
                if row.pointer("/item/type").unwrap_or(&Value::Null) == "agentMessage"
                    && row["turnId"].as_str() == self.native.as_deref()
                    && let Some(p) = &mut self.prompt
                {
                    p.response = row
                        .pointer("/item/text")
                        .unwrap_or(&Value::Null)
                        .as_str()
                        .unwrap_or_default()
                        .into();
                }
                self.flush(row["turnId"].as_str(), facts).await?;
            }
        }
        self.initialized = true;
        for turn in history.turns {
            let id = turn
                .get("id")
                .unwrap_or(&Value::Null)
                .as_str()
                .ok_or(Failure::Invalid)?;
            let method = if turn.get("status").unwrap_or(&Value::Null) == "inProgress" {
                "turn/started"
            } else if self.native.as_deref() == Some(id) {
                "turn/completed"
            } else {
                self.finished.insert(id.into());
                continue;
            };
            self.observe(
                json!({"method":method,"params":{"threadId":self.held.session.0,"turn":turn}}),
            )
            .await?;
        }
        Ok(())
    }
    pub async fn drive(
        &mut self,
        mut receiver: mpsc::Receiver<Work>,
        owner: Arc<dyn HarnessOwnerEvents<ProviderAuthStatus>>,
    ) {
        if let Ok(result) = self
            .held
            .connection
            .request::<vendor_protocol::codex::GetAccountParams>(json!({"refreshToken":false}))
            .await
        {
            let _admission = owner.report_connection_auth(auth_status(
                result.pointer("/account/type").unwrap_or(&Value::Null),
            ));
        }
        let initial = std::mem::take(&mut self.held.history);
        if self.reconcile(initial).await.is_err() {
            return;
        }
        loop {
            let step = tokio::select! {
                frame = self.held.connection.receive() => match frame {
                    Ok(value) if value.get("method").unwrap_or(&Value::Null)=="account/updated" => {
                       let _admission=owner.report_connection_auth(auth_status(value.pointer("/params/authMode").unwrap_or(&Value::Null)));
                       Ok(())
                    }
                    Ok(value) => self.observe(value).await,
                    Err(error) => Err(error),
                },
                Some(answer) = self.requests.answers.recv() => self.reply(answer).await,
                work = receiver.recv() => match work {
                    Some(frame) => self.dispatch(frame).await,
                    None => return,
                }
            };
            if step.is_err() {
                match self.repair().await {
                    Ok(history) => {
                        if self.reconcile(history).await.is_ok() {
                            continue;
                        }
                    }
                    Err(Failure::NotFound) if !self.materialized => {
                        let notice=session_event_model::TypedItemFact::Drafted{
                            correlation:session_event_model::ItemCorrelation{
                                family:session_event_model::ItemFamily::SessionNote,
                                source_key:session_event_model::SourceItemKey::LocalHandle(1),
                            },
                            body:session_event_model::DraftItemBody::Session(
                                switchboard_session_payloads::SessionBody::Notice{text:"Thread not found. The connection ended before its first turn.".into()}
                            ),
                        };
                        let _reported = self.flush(None, vec![notice]).await;
                    }
                    Err(_) => {}
                }
                self.settle_unknown();
                if self.link == LinkState::HarnessGone {
                    self.approvals
                        .connection_lost_for_run(&self.held.session.0, self.run);
                    let _sent = owner.report_harness_gone().await;
                } else {
                    let _sent = self
                        .events
                        .send(LifecycleFact::RunObservationFailed {
                            run: self.run.generation,
                        })
                        .await;
                }
                return;
            }
        }
    }
}

fn auth_status(mode: &Value) -> ProviderAuthStatus {
    match mode.as_str() {
        Some("apikey" | "apiKey") => ProviderAuthStatus::ApiKey {
            label: "API key".into(),
        },
        Some("chatgpt" | "chatgptAuthTokens") => ProviderAuthStatus::Account {
            label: "ChatGPT".into(),
        },
        Some(_) => ProviderAuthStatus::External {
            label: "Codex".into(),
        },
        None => ProviderAuthStatus::NotReported,
    }
}
