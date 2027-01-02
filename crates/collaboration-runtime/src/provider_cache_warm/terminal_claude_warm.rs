//! Terminal peers have no managed owner. Track a single outstanding warm input per live CLI.
use super::{WARM_PROMPT_TEXT, machine_instant, warm_instant};
use futures_util::future::BoxFuture;
use provider_session_machines::{
    MonotonicInstant,
    cache_warm_policy::WarmInstant,
    session_warm_machine::{
        PolicySlot, SessionWarm, SessionWarmEffect as Effect, SessionWarmEvent as Event,
        SessionWarmState as Phase, WarmCadence as PolicyWarmCadence,
    },
};
use router_clock::RuntimeClock;
use session_event_model::InputId;
use std::{collections::HashMap, sync::Arc, time::Duration};

use tokio_util::sync::CancellationToken;

const WARM_IN_FLIGHT_SETTLE_GRACE: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalPeerStatus {
    Idle,
    Busy,
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TerminalPeerSnapshot {
    pub session_id: String,
    pub started_at: i64,
    pub status: TerminalPeerStatus,
    pub status_updated_at: Option<i64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalWarmWriteOutcome {
    Delivered,
    Busy,
    Unavailable,
}

pub trait TerminalClaudePeerPort: Send + Sync {
    fn last_activity_was_idle_compaction(&self, _session_id: &str) -> BoxFuture<'_, bool> {
        Box::pin(std::future::ready(false))
    }
    fn live_interactive_cli_sessions(&self) -> BoxFuture<'_, Option<Vec<TerminalPeerSnapshot>>>;
    /// Recheck the same idle peer observed by the last inventory before writing.
    fn write_warm_if_idle(
        &self,
        session_id: String,
        text: String,
    ) -> BoxFuture<'_, TerminalWarmWriteOutcome>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalWarmPolicyLookup {
    Resolved(Option<PolicyWarmCadence>),
    Unavailable,
}

pub trait TerminalKeepWarmPolicyPort: Send + Sync {
    fn owed_retry_wake(&self) -> Option<futures_util::stream::BoxStream<'static, ()>> {
        None
    }

    fn changes(&self) -> futures_util::stream::BoxStream<'static, Option<super::WarmChangeScope>> {
        Box::pin(futures_util::stream::pending())
    }
    fn terminal_policy(&self, session_id: String) -> BoxFuture<'_, TerminalWarmPolicyLookup>;
}

struct SubmittedWarm {
    input: InputId,
    warm_submitted_utc: i64,
    warm_submitted: WarmInstant,
}

struct TerminalActivity {
    started_at: i64,
    retry_attempt: usize,
    owed: Option<futures_util::stream::BoxStream<'static, ()>>,
    cached: Option<Option<PolicyWarmCadence>>,
    busy: bool,
    warm_in_flight: Option<SubmittedWarm>,
    cell: SessionWarm,
    next: Option<MonotonicInstant>,
}

impl TerminalActivity {
    fn new(started_at: i64) -> Self {
        Self {
            started_at,
            retry_attempt: 0,
            owed: None,
            cached: None,
            busy: false,
            warm_in_flight: None,
            cell: SessionWarm::new(PolicySlot::Stale),
            next: None,
        }
    }

    fn observe(
        &mut self,
        peer: &TerminalPeerSnapshot,
        at: WarmInstant,
        initial: Option<WarmInstant>,
    ) {
        match peer.status {
            TerminalPeerStatus::Busy => {
                self.busy = true;
                return;
            }
            TerminalPeerStatus::Other => return,
            TerminalPeerStatus::Idle => {}
        }
        // A short turn may never be seen busy. Some peers round or omit status times.
        if !self.busy && initial.is_none() {
            let Some(warm) = self.warm_in_flight.as_ref() else {
                return;
            };
            if peer
                .status_updated_at
                .is_none_or(|stamp| stamp <= warm.warm_submitted_utc)
            {
                if at.elapsed_since(warm.warm_submitted) >= WARM_IN_FLIGHT_SETTLE_GRACE
                    && let Some(warm) = self.warm_in_flight.take()
                {
                    self.cell.apply(Event::WarmRefused { input: warm.input });
                    self.next = None;
                    tracing::debug!(event="keep_warm_terminal_unobserved",session=%peer.session_id);
                }
                return;
            }
        }
        self.busy = false;
        let input = self.warm_in_flight.take().map(|warm| {
            tracing::debug!(event = "keep_warm_terminal_completed", session = %peer.session_id);
            warm.input
        });
        self.cell.apply(Event::TurnStarted { input });
        for effect in self.cell.apply(Event::TurnEnded {
            at: initial.unwrap_or(at),
            now: at,
            usage: None,
        }) {
            if let Effect::RecordWarmPingMetric(record) = effect {
                super::record_ping(super::WarmHarness::Claude, &peer.session_id, record);
            }
        }
        self.retry_attempt = 0;
        self.owed = None;
        self.next = Some(at.mono);
    }

    fn prepare(&mut self, now: WarmInstant, policy: Option<PolicyWarmCadence>) -> Option<InputId> {
        if self.busy || self.warm_in_flight.is_some() || self.next.is_none_or(|due| now.mono < due)
        {
            return None;
        }
        self.next = None;
        if let Phase::ResolvingPolicy { .. } = self.cell.phase {
            self.cell.apply(Event::PolicyResolved {
                epoch: self.cell.epoch,
                resolved: Some(policy),
                now,
            });
        }
        let Phase::Armed { deadline, .. } = self.cell.phase else {
            return None;
        };
        if now.mono < deadline {
            self.next = Some(deadline);
            return None;
        }
        self.cell
            .apply(Event::TimerFired {
                epoch: self.cell.epoch,
                input: InputId::generate(),
                now,
            })
            .into_iter()
            .find_map(|effect| {
                if let Effect::SubmitWarm { input, .. } = effect {
                    Some(input)
                } else {
                    None
                }
            })
    }
}

pub struct TerminalClaudeWarmCoordinator {
    peers: Arc<dyn TerminalClaudePeerPort>,
    resolver: Arc<dyn TerminalKeepWarmPolicyPort>,
    clock: Arc<dyn RuntimeClock>,
    sessions: HashMap<String, TerminalActivity>,
}

impl TerminalClaudeWarmCoordinator {
    pub fn new(
        peers: Arc<dyn TerminalClaudePeerPort>,
        resolver: Arc<dyn TerminalKeepWarmPolicyPort>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            peers,
            resolver,
            clock,
            sessions: HashMap::new(),
        }
    }

    pub async fn run(mut self, stop: CancellationToken) -> std::io::Result<()> {
        tokio::select! {
            biased;
            () = stop.cancelled() => {},
            () = async {
                use futures_util::StreamExt as _;
                let mut changes = self.resolver.changes();
                loop {
                    self.scan().await;
                    tokio::select! {
                        () = self.clock.sleep_for(Duration::from_secs(1)) => {}
                        () = std::future::poll_fn(|cx| {
                            use std::task::Poll;
                            for state in self.sessions.values_mut() {
                                if state.next.is_none() && let Some(stream) = &mut state.owed {
                                    match stream.as_mut().poll_next(cx) {
                                        Poll::Ready(Some(())) => {
                                            state.next = Some(machine_instant(self.clock.as_ref()));
                                            return Poll::Ready(());
                                        }
                                        Poll::Ready(None) => state.owed = None,
                                        Poll::Pending => {}
                                    }
                                }
                            }
                            Poll::Pending
                        }) => {}
                        Some(_) = changes.next() => {
                            self.invalidate_policy();
                        }
                    }
                }
            } => {}
        }
        Ok(())
    }

    fn invalidate_policy(&mut self) {
        let now = machine_instant(self.clock.as_ref());
        for state in self.sessions.values_mut() {
            if !matches!(state.cell.phase, Phase::ResolvingPolicy { .. }) {
                state.cell.apply(Event::PolicyInvalidated);
            }
            state.cached = None;
            state.retry_attempt = 0;
            state.owed = None;
            state.next = Some(now);
        }
    }

    async fn scan(&mut self) {
        let Some(inventory) = self.peers.live_interactive_cli_sessions().await else {
            return;
        };
        let mut previous = std::mem::take(&mut self.sessions);
        for peer in inventory {
            let key = peer.session_id.clone();
            let prior = previous
                .remove(&key)
                .filter(|state| state.started_at == peer.started_at);
            let now = warm_instant(self.clock.as_ref());
            let utc = self.clock.utc_now().timestamp();
            let initial = peer
                .status_updated_at
                .filter(|at| prior.is_none() && *at >= peer.started_at && *at <= utc)
                .map(|at| now.before(Duration::from_secs(utc.abs_diff(at))));
            let mut state = prior.unwrap_or_else(|| TerminalActivity::new(peer.started_at));
            if state.busy
                && peer.status == TerminalPeerStatus::Idle
                && state.warm_in_flight.is_none()
                && self.peers.last_activity_was_idle_compaction(&key).await
            {
                state.busy = false;
                self.sessions.insert(key, state);
                continue;
            }
            state.observe(&peer, now, initial);
            if peer.status == TerminalPeerStatus::Idle
                && state.warm_in_flight.is_none()
                && state.next.is_some_and(|due| now.mono >= due)
            {
                let policy = match state.cached {
                    Some(cached) => cached,
                    None => match self.resolver.terminal_policy(key.clone()).await {
                        TerminalWarmPolicyLookup::Resolved(policy) => {
                            state.cached = Some(policy);
                            state.retry_attempt = 0;
                            state.owed = None;
                            policy
                        }
                        TerminalWarmPolicyLookup::Unavailable => {
                            state.next = super::POLICY_RETRIES
                                .get(state.retry_attempt)
                                .map(|delay| machine_instant(self.clock.as_ref()).after(*delay));
                            if state.next.is_some() {
                                state.retry_attempt += 1;
                                tracing::debug!(
                                    "terminal keep-warm policy unavailable, retry scheduled"
                                );
                            } else if state.owed.is_none() {
                                state.owed = self.resolver.owed_retry_wake();
                            }
                            self.sessions.insert(key, state);
                            continue;
                        }
                    },
                };
                if let Some(input) = state.prepare(warm_instant(self.clock.as_ref()), policy) {
                    self.submit(&key, &mut state, input).await;
                }
            }
            self.sessions.insert(key, state);
        }
    }

    async fn submit(&mut self, key: &str, state: &mut TerminalActivity, input: InputId) {
        let warm_submitted_utc = self.clock.utc_now().timestamp();
        match self
            .peers
            .write_warm_if_idle(key.to_owned(), WARM_PROMPT_TEXT.to_owned())
            .await
        {
            TerminalWarmWriteOutcome::Delivered => {
                tracing::debug!(event = "keep_warm_terminal_delivered", session = %key);
                state.warm_in_flight = Some(SubmittedWarm {
                    input,
                    warm_submitted_utc,
                    warm_submitted: warm_instant(self.clock.as_ref()),
                });
            }
            TerminalWarmWriteOutcome::Busy | TerminalWarmWriteOutcome::Unavailable => {
                state.cell.apply(Event::WarmRefused { input });
                state.next = None;
                tracing::debug!(event = "keep_warm_refused", session = %key, reason = "terminal unavailable or busy");
            }
        }
    }
}

#[cfg(test)]
#[path = "terminal_claude_warm_test.rs"]
mod tests;
