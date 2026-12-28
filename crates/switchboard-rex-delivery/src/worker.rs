//! One queue and one clock. Deferred work never sleeps inside a recipient's turn.
use crate::{
    binding_registry::RexTry,
    domain::{
        RexFallbackConfig, RexNudgeKind, RexNudgeOutcome as Outcome, RexSkipReason as Skip,
        RexUnavailableReason as Failure, VerifiedRexBinding,
    },
    registrar::RexServices,
};
use router_clock::ClockInstant;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
    time::Duration,
};
use switchboard_message_custody::fallback_nudge::{
    FallbackNudgePort, WaitingFallbackBatch, WaitingFallbackPayload,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use workspace_ids::{ApprovalRequestId, MessageId, SessionRef};

#[path = "safety_gate.rs"]
mod safety_gate;

const RETRY: Duration = Duration::from_secs(60);
/// As long as an approval waits for its answer. A chat can work for most of that time.
const TTL: Duration = Duration::from_secs(3600);
const CAPACITY: usize = 256;
enum Hint {
    Waiting(WaitingFallbackPayload),
    Read(Vec<MessageId>),
    Observed(Vec<ApprovalRequestId>),
}
struct Command {
    session: SessionRef,
    hint: Hint,
    arrival: ClockInstant,
}

pub struct RexFallbackNudgeHandle {
    sender: mpsc::Sender<Command>,
    clock: Arc<dyn router_clock::RuntimeClock>,
}
impl RexFallbackNudgeHandle {
    fn submit(&self, session: SessionRef, hint: Hint) {
        if self
            .sender
            .try_send(Command {
                session,
                hint,
                arrival: self.clock.monotonic_now(),
            })
            .is_err()
        {
            tracing::debug!(outcome=?Outcome::Unavailable(Failure::QueueFull),"Rex hint dropped");
        }
    }
}
impl FallbackNudgePort for RexFallbackNudgeHandle {
    fn enqueue_waiting(&self, batch: WaitingFallbackBatch) {
        self.submit(batch.target, Hint::Waiting(batch.payload));
    }
    fn notify_inbox_read(&self, target: &SessionRef, ids: &[MessageId]) {
        self.submit(target.clone(), Hint::Read(ids.to_vec()));
    }
    fn notify_approvals_observed(&self, target: &SessionRef, ids: &[ApprovalRequestId]) {
        self.submit(target.clone(), Hint::Observed(ids.to_vec()));
    }
}
fn remember<T: Eq>(set: &mut VecDeque<T>, item: T) {
    if !set.contains(&item) {
        if set.len() == CAPACITY {
            set.pop_front();
        }
        set.push_back(item);
    }
}
struct QuietProbe {
    started_at: ClockInstant,
}
#[derive(Default)]
struct RexSessionNudgeState {
    binding_id: uuid::Uuid,
    nudged_inbox_items: VecDeque<MessageId>,
    nudged_approval_ids: VecDeque<ApprovalRequestId>,
    inbox: VecDeque<MessageId>,
    pending_approvals: VecDeque<(ApprovalRequestId, ClockInstant)>,
    last_nudged_at: Option<ClockInstant>,
    pending_quiet_probe: Option<QuietProbe>,
    deadline: Option<ClockInstant>,
}
impl RexSessionNudgeState {
    fn merge(&mut self, hint: Hint, arrival: ClockInstant) {
        match hint {
            Hint::Read(ids) => {
                for id in ids {
                    self.inbox.retain(|other| other != &id);
                    remember(&mut self.nudged_inbox_items, id);
                }
            }
            Hint::Observed(ids) => {
                if ids.is_empty() {
                    for (id, _) in self.pending_approvals.drain(..) {
                        remember(&mut self.nudged_approval_ids, id);
                    }
                }
                for id in ids {
                    self.pending_approvals.retain(|(other, _)| other != &id);
                    remember(&mut self.nudged_approval_ids, id);
                }
            }
            Hint::Waiting(payload) => {
                match payload {
                    WaitingFallbackPayload::Direct { message_ids }
                    | WaitingFallbackPayload::Wake { message_ids } => {
                        for id in message_ids {
                            if !self.nudged_inbox_items.contains(&id) {
                                remember(&mut self.inbox, id);
                            }
                        }
                    }
                    WaitingFallbackPayload::ApprovalNotice { approval_ids } => {
                        for id in approval_ids {
                            if self.nudged_approval_ids.contains(&id)
                                || self.pending_approvals.iter().any(|(prev, _)| prev == &id)
                            {
                                continue;
                            }
                            if self.pending_approvals.len() == 64 {
                                self.pending_approvals.pop_front();
                            }
                            self.pending_approvals.push_back((id, arrival + TTL));
                        }
                    }
                }
                if self.kind().is_none() {
                    tracing::debug!(outcome = ?Outcome::SkippedCoalesced(crate::domain::RexCoalesced::AlreadyNudged), "Rex fallback");
                } else if self.deadline.is_none() {
                    self.deadline = Some(arrival);
                }
            }
        }
        if self.kind().is_none() {
            self.clear_timer();
        }
    }
    fn clear_timer(&mut self) {
        self.deadline = None;
        self.pending_quiet_probe = None;
    }
    fn kind(&self) -> Option<RexNudgeKind> {
        match (self.inbox.is_empty(), self.pending_approvals.is_empty()) {
            (true, true) => None,
            (false, true) => Some(RexNudgeKind::Inbox),
            (true, false) => Some(RexNudgeKind::Approval),
            (false, false) => Some(RexNudgeKind::Combined),
        }
    }
    fn sent(&mut self, submitted: RexNudgeKind, now: ClockInstant, cooldown: Duration) {
        self.last_nudged_at = Some(now);
        if submitted != RexNudgeKind::Approval {
            for id in self.inbox.drain(..) {
                remember(&mut self.nudged_inbox_items, id);
            }
        }
        if submitted != RexNudgeKind::Inbox {
            for (id, _) in self.pending_approvals.drain(..) {
                remember(&mut self.nudged_approval_ids, id);
            }
        }
        self.clear_timer();
        if self.kind().is_some() {
            self.deadline = Some(now + cooldown);
        }
    }
}

pub struct RexFallbackNudgeWorker {
    services: RexServices,
    config: RexFallbackConfig,
    receiver: mpsc::Receiver<Command>,
    sessions: BTreeMap<SessionRef, RexSessionNudgeState>,
}
impl RexFallbackNudgeWorker {
    pub fn new(
        services: RexServices,
        config: RexFallbackConfig,
    ) -> (Arc<RexFallbackNudgeHandle>, Self) {
        let (sender, receiver) = mpsc::channel(CAPACITY);
        (
            Arc::new(RexFallbackNudgeHandle {
                sender,
                clock: services.clock.clone(),
            }),
            Self {
                services,
                config,
                receiver,
                sessions: BTreeMap::new(),
            },
        )
    }
    pub async fn run(mut self, shutdown: CancellationToken) {
        if !self.config.enabled {
            return;
        }
        self.take_over_saved_panes(&shutdown).await;
        loop {
            let next = self.sessions.values().filter_map(|s| s.deadline).min();
            let clock = self.services.clock.clone();
            tokio::select! {
                biased;
                () = shutdown.cancelled() => return,
                () = async {
                    match next {
                        Some(deadline) => clock.sleep_until(deadline).await,
                        None => std::future::pending().await,
                    }
                } => {},
                input = self.receiver.recv() => {
                    let Some(command) = input else { return };
                    self.merge(command);
                }
            }
            // Cap the drain so a continuous producer cannot starve an armed deadline.
            for _ in 0..CAPACITY {
                let Ok(command) = self.receiver.try_recv() else {
                    break;
                };
                self.merge(command);
            }
            let now = clock.monotonic_now();
            let due: Vec<_> = self
                .sessions
                .iter()
                .filter(|(_, s)| s.deadline.is_some_and(|d| d <= now))
                .map(|(session, _)| session.clone())
                .collect();
            for session in due {
                tokio::select! {
                    biased;
                    () = shutdown.cancelled() => return,
                    () = self.attempt(&session) => {},
                }
            }
        }
    }
    /// A saved pane that is gone is forgotten now, so that nobody counts on it. One that Rex
    /// cannot answer for stays: the same checks run again before every line.
    async fn take_over_saved_panes(&self, shutdown: &CancellationToken) {
        let services = &self.services;
        let saved = services.registry.load(services.process.owner_uid()).await;
        for (session, binding) in saved {
            tokio::select! {
                biased;
                () = shutdown.cancelled() => return,
                gone = safety_gate::pane_is_gone(services, &binding) => if let Some(reason) = gone {
                    services.registry.retire(&session, binding.binding_id, reason).await;
                },
            }
        }
    }
    fn merge(&mut self, command: Command) {
        let Some(binding) = self.services.registry.get(&command.session) else {
            self.sessions.remove(&command.session);
            return;
        };
        let state = self.sessions.entry(command.session).or_default();
        if state.binding_id != binding.binding_id {
            *state = RexSessionNudgeState {
                binding_id: binding.binding_id,
                ..Default::default()
            };
        }
        state.merge(command.hint, command.arrival);
    }
    async fn attempt(&mut self, session: &SessionRef) {
        let Some(state) = self.sessions.get_mut(session) else {
            return;
        };
        let Some(binding) = self
            .services
            .registry
            .get(session)
            .filter(|b| b.binding_id == state.binding_id)
        else {
            self.sessions.remove(session);
            return;
        };
        let now = self.services.clock.monotonic_now();
        state
            .pending_approvals
            .retain(|(_, expires)| *expires > now);
        let Some(kind) = state.kind() else {
            state.clear_timer();
            return;
        };
        let cooldown = Duration::from_secs(self.config.cooldown_secs);
        if let Some(at) = state.last_nudged_at.map(|t| t + cooldown)
            && at > now
        {
            state.deadline = Some(at);
            tracing::debug!(outcome=?Outcome::SkippedCoalesced(crate::domain::RexCoalesced::CooldownActive));
            return;
        }
        let outcome = state
            .deliver(&self.services, session, &binding, &self.config, kind)
            .await;
        report_outcome(&self.services, session, outcome);
        let now = self.services.clock.monotonic_now();
        match outcome {
            Outcome::Nudged(submitted) => state.sent(submitted, now, cooldown),
            Outcome::SkippedForegroundMismatch(Skip::QuietWindowPending) => {}
            // Not being admitted sends nothing, but proves nothing about the pane: the answer is
            // also "no" for a moment while the enrollment cannot be read.
            Outcome::Unavailable(
                Failure::BlockClosed | Failure::ServerRestarted | Failure::NoBinding,
            )
            | Outcome::SkippedForegroundMismatch(Skip::PaneExited | Skip::HarnessExitedOrReused) => {
                self.services
                    .registry
                    .retire(session, binding.binding_id, outcome)
                    .await;
                self.sessions.remove(session);
            }
            Outcome::SkippedForegroundMismatch(_)
            | Outcome::Unavailable(_)
            | Outcome::SkippedCoalesced(_) => {
                state.clear_timer();
                // Custody offers waiting mail again at every minute, also after the chat's turn has
                // ended. Only one-shot notices need a retry.
                state.inbox.clear();
                if !state.pending_approvals.is_empty() {
                    state.deadline = Some(now + RETRY);
                }
                if outcome == Skip::OtherChatOpen.into() {
                    self.services.hand_over(session, &binding).await;
                }
            }
        }
    }
}
/// Everybody can read the last outcome (`codex-router doctor`). The log gets a line only when a try
/// did not reach the pane for another reason than the time before.
fn report_outcome(services: &RexServices, session: &SessionRef, outcome: Outcome) {
    if outcome == Outcome::SkippedForegroundMismatch(Skip::QuietWindowPending) {
        return;
    }
    let at_ms = services.clock.utc_now().timestamp_millis();
    let changed = services.registry.tried(session, RexTry { at_ms, outcome });
    if changed && !matches!(outcome, Outcome::Nudged(_)) {
        tracing::warn!(session = %session.session_id, reason = %outcome, "a chat in Rex was not told that something waits");
    }
}
impl RexSessionNudgeState {
    async fn deliver(
        &mut self,
        services: &RexServices,
        session: &SessionRef,
        binding: &VerifiedRexBinding,
        config: &RexFallbackConfig,
        kind: RexNudgeKind,
    ) -> Outcome {
        let submitted = match self.guard(services, session, binding, config).await {
            Ok(pane) => safety_gate::submit(services, session, binding, config, pane, kind).await,
            Err(outcome) => Err(outcome),
        };
        submitted.map_or_else(|outcome| outcome, Outcome::Nudged)
    }
}

#[cfg(test)]
#[path = "worker_test.rs"]
mod tests;
