//! One task owns a connection until the generation retires.
use super::{
    Arc, CodexScope, Failure, HarnessRequestPayloads, HeldThread, History, OwnerApprovalBindings,
    ProviderAuthStatus, SessionLifecyclePort, Value, Work, item_projection, json, mpsc,
};
use crate::session_machines::{LinkEvent, LinkState, TurnEvent, TurnState};
use router_clock::ClockInstant;
use std::{collections::HashSet, time::Duration};
use switchboard_harness_contracts::{
    HarnessOwnerEvents, LifecycleFact, ObservedRunActivity, RequestPolicy, SessionObservation,
    StreamTurn, TransportRun,
};
use vendor_protocol::codex::ThreadUnsubscribeParams;

// Codex can repeat an outstanding request after the resumed snapshot and an idle read.
// Bound the wait for that repeat without extending it for unrelated traffic.
const REQUEST_REOFFER_GRACE: Duration = Duration::from_secs(2);

pub(crate) struct Reader<P: HarnessRequestPayloads> {
    pub(crate) answers: Arc<tokio::sync::Notify>,
    pub(crate) observed_lease: super::ObservedLease,
    reoffer_deadline: Option<ClockInstant>,
    initialized: bool,
    pub(crate) items: item_projection::ItemStream,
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
        observed_lease: super::ObservedLease,
    ) -> Self {
        let materialized = !held.history.turns.is_empty();
        Self {
            answers: Arc::default(),
            observed_lease,
            reoffer_deadline: None,
            initialized: false,
            items: item_projection::ItemStream::default(),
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
        let clock = link.inputs.clock.clone();
        let _sent = router_clock::timeout(
            clock.as_ref(),
            Duration::from_secs(2),
            link.send(unsubscribe),
        )
        .await;
    }
    pub fn end_requests(&self, gone: bool) {
        if let Some(scope) = self.approvals.approval_custody() {
            scope.run_ended(self.run, gone)
        }
    }
    async fn repair(&mut self) -> Result<History, Failure> {
        if let Some(scope) = self.approvals.approval_custody() {
            scope.begin_repair(self.run)
        }
        self.link.advance(LinkEvent::Cut);
        let inputs = self.held.connection.inputs.clone();
        let clock = inputs.clock.clone();
        let mut delay = Duration::from_millis(100);
        let deadline = clock.monotonic_now().after(Duration::from_secs(10));
        loop {
            if !self.materialized && self.prompt.is_none() {
                return Err(Failure::NotFound);
            }
            if !self.held.connection.server.liveness.is_alive() {
                self.link.advance(LinkEvent::Gone);
                return Err(Failure::Lost);
            }
            self.link.advance(LinkEvent::Alive);
            let attempt = async {
                clock.sleep_for(delay).await;
                let mut next = self
                    .held
                    .connection
                    .repair_socket(self.held.session.clone())
                    .await?;
                if !self.held.connection.server.liveness.is_alive() {
                    return Err(Failure::Migrated);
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
                Ok(Err(
                    error @ (Failure::NotFound | Failure::LiveElsewhere | Failure::Migrated),
                )) => return Err(error),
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
    pub(crate) async fn flush(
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
    fn expire_missing_requests(&mut self, at: ClockInstant) {
        if let Some(deadline) = self.reoffer_deadline
            && at >= deadline
        {
            self.reoffer_deadline = None;
            if let Some(scope) = self.approvals.approval_custody() {
                scope.reconcile(self.run);
            }
        }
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
                    if let Some(scope) = self.approvals.approval_custody() {
                        scope.turn_ended(self.run, id)
                    }
                    let usage = self.items.finish_turn(id);
                    self.flush(Some(id), usage).await?;
                    self.observed_lease.clear();
                    self.finished.clear();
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
                if params["turnId"].as_str().is_some_and(|id| {
                    self.finished.contains(id) || self.native.as_deref() != Some(id)
                }) {
                    return Ok(());
                }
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
        self.recover_prompt(&history);
        if let Some(native) = self.native.as_deref()
            && !history.turns.iter().any(|row| row["id"] == native)
        {
            // A partial snapshot cannot prove a still-running or completed turn.
            return Err(Failure::Invalid);
        }
        self.finished.clone_from(&history.finished);
        for row in &history.items {
            if self.initialized
                && row["turnId"].as_str() != self.native.as_deref()
                && row["turnId"]
                    .as_str()
                    .is_some_and(|id| history.finished.contains(id))
            {
                continue;
            }
            let done = history.is_complete(row);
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
            self.end_requests(false);
            return;
        }
        let clock = self.held.connection.inputs.clock.clone();
        loop {
            // Drain RPC-interleaved frames before dispatching new work.
            let step = if let Some((received_at, frame)) = self.held.connection.pop_buffered() {
                self.expire_missing_requests(received_at);
                self.observe(frame).await
            } else {
                self.expire_missing_requests(clock.monotonic_now());
                let deadline = self.reoffer_deadline;
                tokio::select! {
                    () = async {
                        if let Some(at) = deadline {
                            clock.sleep_until(at).await;
                        }
                    }, if deadline.is_some() => continue,
                    frame = self.held.connection.read() => match frame {
                        Ok(value) if value.get("method").unwrap_or(&Value::Null)=="account/updated" => {
                           let _admission=owner.report_connection_auth(auth_status(value.pointer("/params/authMode").unwrap_or(&Value::Null)));
                           Ok(())
                        }
                        Ok(value) => {
                            // The timer and a new request can become ready in the same poll.
                            self.expire_missing_requests(clock.monotonic_now());
                            self.observe(value).await
                        },
                        Err(error) => Err(error),
                    },
                    () = self.answers.notified() => self.send_decisions().await,
                    work = receiver.recv() => match work {
                        Some(frame) => self.dispatch(frame).await,
                        None => return,
                    }
                }
            };
            if step.is_err() {
                match self.repair().await {
                    Ok(history) => {
                        if self.reconcile(history).await.is_ok() {
                            self.reoffer_deadline = self
                                .native
                                .as_ref()
                                .map(|_| clock.monotonic_now().after(REQUEST_REOFFER_GRACE));
                            continue;
                        }
                    }
                    Err(Failure::Migrated) => self.end_requests(true),
                    Err(Failure::NotFound) if !self.materialized && self.prompt.is_none() => {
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
                self.end_requests(self.link == LinkState::HarnessGone);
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
