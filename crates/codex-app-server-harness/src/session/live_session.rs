//! One task owns a connection until the generation retires.
use crate::session::{
    connection::{Failure, open_parameters},
    session_machines::{LinkEvent, LinkState, TurnEvent, TurnState},
    work_frame::Work,
};
use crate::{
    approvals::reply_slots::{AwaitingLease, CodexScope},
    projection::{item_projection, thread_history::History},
    provider::{HeldThread, ObservedLease},
};
use futures_util::FutureExt;
use provider_session_machines::harness_lifecycle::SessionLifecyclePort;
use router_clock::ClockInstant;
use serde_json::{Value, json};
use session_event_model::{HarnessRequestPayloads, ProviderAuthStatus};
use std::{
    collections::{HashSet, VecDeque},
    sync::Arc,
    time::Duration,
};
use switchboard_harness_approval_custody::OwnerApprovalBindings;
use switchboard_harness_contracts::{
    DispatchAuthorization, HarnessOwnerEvents, LifecycleFact, ObservedRunActivity, RequestPolicy,
    ReservedWorkReply, SessionObservation, StreamTurn, TransportRun, TurnId,
};
use tokio::sync::mpsc;
use vendor_protocol::codex::ThreadUnsubscribeParams;

// Codex can repeat an outstanding request after the resumed snapshot and an idle read.
// Bound the wait for that repeat without extending it for unrelated traffic.
const REQUEST_REOFFER_GRACE: Duration = Duration::from_secs(2);

pub(super) struct PendingPrompt {
    pub(super) turn: TurnId,
    pub(super) client_id: Option<String>,
    pub(super) interrupt_requested: bool,
    pub(super) auth: DispatchAuthorization,
    pub(super) reply: ReservedWorkReply,
    pub(super) response: String,
}

#[derive(Default)]
pub(super) struct TurnError {
    pub(super) message: Option<String>,
    pub(super) http_status: Option<i64>,
}

pub(super) struct Reader<P: HarnessRequestPayloads> {
    pub(crate) answers: Arc<tokio::sync::Notify>,
    pub(crate) observed_lease: ObservedLease,
    pub(crate) awaiting_lease: VecDeque<AwaitingLease>,
    pub(crate) running_reported_at: Option<ClockInstant>,
    initialized: bool,
    pub(super) terminal_error: TurnError,
    pub(crate) items: item_projection::ItemStream,
    pub(crate) prompt: Option<PendingPrompt>,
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
        observed_lease: ObservedLease,
    ) -> Self {
        let materialized = !held.history.turns.is_empty();
        Self {
            answers: Arc::default(),
            observed_lease,
            awaiting_lease: VecDeque::new(),
            running_reported_at: None,
            initialized: false,
            terminal_error: TurnError::default(),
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
    pub fn end_requests(&mut self, gone: bool) {
        self.awaiting_lease.clear();
        if let Some(scope) = self.approvals.approval_custody() {
            scope.run_ended(self.run, gone)
        }
    }
    async fn repair(&mut self) -> Result<History, Failure> {
        if let Some(scope) = self.approvals.approval_custody() {
            scope.begin_repair(self.run)
        }
        // No question was published for these socket-local callbacks. Only a
        // repeated frame may be answered on the replacement socket.
        self.awaiting_lease.clear();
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
                if !self.held.connection.server.liveness.is_alive() {
                    return Err(Failure::Lost);
                }
                let mut next = self
                    .held
                    .connection
                    .repair_socket(self.held.session.clone())
                    .await?;
                if !self.held.connection.server.liveness.is_alive() {
                    return Err(Failure::Migrated);
                }
                self.link.advance(LinkEvent::Opened);
                let params = open_parameters(&self.held.setup, &inputs)
                    .await
                    .map_err(|_| Failure::Invalid)?;
                next.resume(&self.held.session, params).await?;
                let history = next.history(&self.held.session.0).await?;
                self.held.connection = next;
                Ok(history)
            };
            let result = router_clock::timeout_at(clock.as_ref(), deadline, attempt).await;
            if !self.held.connection.server.liveness.is_alive() {
                self.link.advance(LinkEvent::Gone);
                return Err(Failure::Lost);
            }
            match result {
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
    async fn refresh_skills(&mut self, reload: bool) -> Result<(), Failure> {
        let (paths, skills) = crate::session::skills::discover(
            &mut self.held.connection,
            &self.held.setup.cwd,
            reload,
        )
        .await;
        *crate::provider::lock(&self.held.skills) = paths;
        self.events
            .send(LifecycleFact::SkillView {
                run: self.run.generation,
                view: skills.into(),
            })
            .await
            .map_err(|_| Failure::Lost)
    }
    async fn receive_frame(
        &mut self,
        frame: Result<(ClockInstant, Value), Failure>,
        owner: &dyn HarnessOwnerEvents<ProviderAuthStatus>,
    ) -> Result<(), Failure> {
        let (received_at, value) = frame?;
        if value.get("method").and_then(Value::as_str) == Some("skills/changed")
            && value.get("id").is_none()
        {
            return self.refresh_skills(true).await;
        }
        if value.get("method").and_then(Value::as_str) == Some("account/updated") {
            let _admission = owner.report_connection_auth(auth_status(
                value.pointer("/params/authMode").unwrap_or(&Value::Null),
            ));
            return Ok(());
        }
        if value.get("id").is_some() && value.get("method").is_some() {
            return self.server_request(value, received_at).await;
        }
        self.observe(value).await
    }

    async fn observe(&mut self, frame: Value) -> Result<(), Failure> {
        let params = frame.get("params").unwrap_or(&Value::Null);
        if params["threadId"] != self.held.session.0 {
            return Ok(());
        }
        match frame.get("method").unwrap_or(&Value::Null).as_str() {
            Some("serverRequest/resolved") => self.resolved(&params["requestId"]),
            Some("error") => {
                if params["willRetry"] == false
                    && let Some(id) = self.native.as_deref()
                    && params["turnId"].as_str() == Some(id)
                {
                    self.terminal_error = TurnError::from_report(params);
                }
            }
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
                if self.prompt.as_ref().is_some_and(|p| p.client_id.is_none())
                    && self.native.is_none()
                    && self.turn.advance(TurnEvent::Ours)
                {
                    self.native = Some(id.into());
                    if self
                        .prompt
                        .as_mut()
                        .is_some_and(|p| std::mem::take(&mut p.interrupt_requested))
                    {
                        self.interrupt_turn(id).await?;
                    }
                } else if self.turn.advance(TurnEvent::Other) {
                    self.native = Some(id.into());
                    let turn = TurnId((self.held.connection.inputs.next_id)());
                    self.observed_lease.begin_turn(turn);
                    self.activity(ObservedRunActivity::Running).await?;
                    self.events
                        .send(LifecycleFact::ObservedTurnLeaseRequested {
                            run: self.run.generation,
                            turn,
                        })
                        .await
                        .map_err(|_| Failure::Lost)?;
                    self.running_reported_at =
                        Some(self.held.connection.inputs.clock.monotonic_now());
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
                    self.awaiting_lease.clear();
                    let usage = self.items.finish_turn(id);
                    self.flush(Some(id), usage).await?;
                    let failure = self.publish_failure(id, &params["turn"]).await?;
                    self.running_reported_at = None;
                    self.observed_lease.end_turn();
                    self.finished.clear();
                    self.finished.insert(id.into());
                    self.native = None;
                    if self.prompt.is_some() {
                        self.complete(&params["turn"], failure)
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
        if let Some(turn) = &history.truncated_active_turn {
            self.flush(Some(turn), item_projection::truncated_turn_notice(turn))
                .await?;
        }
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
        if self.reconcile(initial).await.is_err() || self.refresh_skills(false).await.is_err() {
            self.end_requests(false);
            return;
        }
        let clock = self.held.connection.inputs.clock.clone();
        let changed = self.observed_lease.changed.clone();
        let mut reoffer_deadline: Option<ClockInstant> = None;
        let mut resumed = false;
        loop {
            let step = if let Some(frame) = self.held.connection.pop_buffered() {
                self.receive_frame(Ok(frame), owner.as_ref()).await
            } else {
                // The grace period starts on returning to socket reads, after
                // snapshot reconciliation and all RPC-interleaved frames.
                if resumed {
                    reoffer_deadline = self
                        .native
                        .as_ref()
                        .map(|_| clock.monotonic_now().after(REQUEST_REOFFER_GRACE));
                    resumed = false;
                }
                let lease_deadline = self.awaiting_lease.front().map(|held| held.deadline);
                let deadline = reoffer_deadline.into_iter().chain(lease_deadline).min();
                let due = deadline.is_some_and(|at| clock.monotonic_now() >= at);
                let leased = lease_deadline.is_some() && self.observed_lease.current().is_some();
                if due || leased {
                    // A blocked event receiver can leave a repeat or a resolution
                    // ready on the socket. Only an idle read proves absence.
                    if let Some(frame) =
                        tokio::task::unconstrained(self.held.connection.read()).now_or_never()
                    {
                        self.receive_frame(frame, owner.as_ref()).await
                    } else {
                        if reoffer_deadline.is_some_and(|at| clock.monotonic_now() >= at) {
                            reoffer_deadline = None;
                            if let Some(scope) = self.approvals.approval_custody() {
                                scope.withdraw_unrepeated_open_requests(self.run);
                            }
                        }
                        if leased || lease_deadline.is_some_and(|at| clock.monotonic_now() >= at) {
                            self.service_held_request().await
                        } else {
                            continue;
                        }
                    }
                } else {
                    tokio::select! {
                        () = async {
                            if let Some(at) = deadline { clock.sleep_until(at).await; }
                        }, if deadline.is_some() => continue,
                        () = changed.notified(), if lease_deadline.is_some() => continue,
                        frame = self.held.connection.read() => self.receive_frame(frame,owner.as_ref()).await,
                        () = self.answers.notified() => self.send_decisions().await,
                        work = receiver.recv() => match work {
                            Some(work) => self.dispatch(work).await,
                            None => return,
                        }
                    }
                }
            };
            if step.is_err() {
                match self.repair().await {
                    Ok(history) => {
                        if self.reconcile(history).await.is_ok()
                            && self.refresh_skills(true).await.is_ok()
                        {
                            resumed = true;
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
