//! Serializes fresh, target-specific terminal observations for mail custody.

use crate::recipient_inventory_readability::InventoryReadabilityLog;
use claude_code_peer_messaging::{
    ClaudeCodeSessionRegistry, PeerCensusAnswer, PeerCensusOutcome, PeerSessionCensus,
};
use collaboration_protocol::SessionId as PeerSessionId;
use router_clock::{ClockInstant, RuntimeClock};
use std::{
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use switchboard_message_custody::{
    custody_operator::CustodyOperatorEvent,
    custody_task::{CustodyEventSink, CustodyTaskEvent},
    recipient_sessions::{
        InventoryRead, RECIPIENT_LOOKUP_BUDGET, SessionId, SessionInventory,
        SessionInventoryAnswer, SessionInventoryPart, SessionInventorySource,
    },
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

const PROBE_REAP_BUDGET: Duration = Duration::from_secs(1);
const UNAVAILABLE: SessionInventoryAnswer = SessionInventoryAnswer::AtLeast(0);

pub struct ClaudeTerminalSessionInventory {
    registry: Arc<ClaudeCodeSessionRegistry>,
    clock: Arc<dyn RuntimeClock>,
    events: Arc<dyn CustodyEventSink>,
    permit: Arc<Semaphore>,
    readability: InventoryReadabilityLog,
}

impl ClaudeTerminalSessionInventory {
    #[must_use]
    pub fn new(
        registry: Arc<ClaudeCodeSessionRegistry>,
        clock: Arc<dyn RuntimeClock>,
        events: Arc<dyn CustodyEventSink>,
    ) -> Self {
        Self {
            registry,
            clock,
            events,
            permit: Arc::new(Semaphore::new(1)),
            readability: InventoryReadabilityLog::new("claude_terminal"),
        }
    }

    fn lookup<'lookup>(
        &'lookup self,
        target: &'lookup SessionId,
        deadline: Option<ClockInstant>,
    ) -> InventoryRead<'lookup> {
        Box::pin(async move {
            let Ok(target) = PeerSessionId::try_from(target.as_str().to_owned()) else {
                return UNAVAILABLE;
            };
            let registry = Arc::clone(&self.registry);
            self.lookup_with(deadline, move |permit, observation| {
                run_terminal_census(registry, target, permit, observation)
            })
            .await
        })
    }

    async fn lookup_with<TObserve>(
        &self,
        cutoff: Option<ClockInstant>,
        observe: impl FnOnce(OwnedSemaphorePermit, TerminalObservation) -> TObserve,
    ) -> SessionInventoryAnswer
    where
        TObserve: Future<Output = PeerCensusOutcome> + Send + 'static,
    {
        let pending = self.readability.track_pending();
        let answer = self.lookup_with_inner(cutoff, observe).await;
        pending.finish();
        answer
    }

    async fn lookup_with_inner<TObserve>(
        &self,
        cutoff: Option<ClockInstant>,
        observe: impl FnOnce(OwnedSemaphorePermit, TerminalObservation) -> TObserve,
    ) -> SessionInventoryAnswer
    where
        TObserve: Future<Output = PeerCensusOutcome> + Send + 'static,
    {
        let deadline =
            cutoff.unwrap_or_else(|| self.clock.monotonic_now().after(RECIPIENT_LOOKUP_BUDGET));
        let budget = self.clock.sleep_until(deadline);
        tokio::pin!(budget);
        let permit = tokio::select! {
            biased;
            () = &mut budget => {
                self.readability.record_unreadable("no_answer_in_time");
                return UNAVAILABLE;
            }
            permit = Arc::clone(&self.permit).acquire_owned() => permit,
        };
        let Ok(permit) = permit else {
            self.readability.record_unreadable("permit_closed");
            return UNAVAILABLE;
        };
        if self.clock.monotonic_now() >= deadline {
            self.readability.record_unreadable("no_answer_in_time");
            return UNAVAILABLE;
        }

        let stop = CancellationToken::new();
        let _stop_on_drop = stop.clone().drop_guard();
        let progress = Arc::new(AtomicUsize::new(0));
        let observation = TerminalObservation {
            deadline,
            clock: Arc::clone(&self.clock),
            stop,
            progress: Arc::clone(&progress),
        };
        let work = observe(permit, observation);
        let events = Arc::clone(&self.events);
        // Cleanup outlives a dropped caller, but the single owned permit
        // bounds both the blocking filesystem work and the process probe.
        let mut worker = tokio::spawn(async move {
            let answer = match work.await {
                PeerCensusOutcome::Answer(answer) => answer,
                PeerCensusOutcome::ProbeReapDeferred { process_id, answer } => {
                    events.record_event(CustodyTaskEvent::Operator(
                        CustodyOperatorEvent::TerminalProbeReapDeferred { process_id },
                    ));
                    answer
                }
            };
            if answer.complete {
                SessionInventoryAnswer::Complete(answer.at_least)
            } else {
                SessionInventoryAnswer::AtLeast(answer.at_least)
            }
        });
        tokio::select! {
            biased;
            answer = &mut worker => match answer {
                Ok(answer @ SessionInventoryAnswer::Complete(_)) => {
                    self.readability.record_readable();
                    answer
                }
                Ok(answer @ SessionInventoryAnswer::AtLeast(_)) => {
                    self.readability.record_unreadable("registry_unreadable");
                    answer
                }
                Err(_) => {
                    self.readability.record_unreadable("worker_failed");
                    SessionInventoryAnswer::AtLeast(progress.load(Ordering::Acquire))
                }
            },
            () = &mut budget => {
                self.readability.record_unreadable("no_answer_in_time");
                SessionInventoryAnswer::AtLeast(progress.load(Ordering::Acquire))
            }
        }
    }
}

#[derive(Clone)]
struct TerminalObservation {
    deadline: ClockInstant,
    clock: Arc<dyn RuntimeClock>,
    stop: CancellationToken,
    progress: Arc<AtomicUsize>,
}

impl TerminalObservation {
    fn is_active(&self) -> bool {
        !self.stop.is_cancelled() && self.clock.monotonic_now() < self.deadline
    }

    async fn stopped(&self) {
        tokio::select! {
            () = self.stop.cancelled() => {},
            () = self.clock.sleep_until(self.deadline) => {},
        }
    }
}

async fn run_terminal_census(
    registry: Arc<ClaudeCodeSessionRegistry>,
    target: PeerSessionId,
    permit: OwnedSemaphorePermit,
    observation: TerminalObservation,
) -> PeerCensusOutcome {
    let scanner = observation.clone();
    let scanned = tokio::task::spawn_blocking(move || {
        let census = scanner
            .is_active()
            .then(|| PeerSessionCensus::scan(&registry, &target, || scanner.is_active()));
        (permit, census)
    })
    .await;
    let Ok((_permit, Some(census))) = scanned else {
        return incomplete_census();
    };
    if !observation.is_active() {
        return incomplete_census();
    }
    census
        .answer(
            || observation.is_active(),
            || observation.stopped(),
            || observation.clock.sleep_for(PROBE_REAP_BUDGET),
            |count| observation.progress.store(count, Ordering::Release),
        )
        .await
}

const fn incomplete_census() -> PeerCensusOutcome {
    PeerCensusOutcome::Answer(PeerCensusAnswer {
        at_least: 0,
        complete: false,
    })
}

impl SessionInventory for ClaudeTerminalSessionInventory {
    fn lookup_session<'lookup>(
        &'lookup self,
        target: &'lookup SessionId,
    ) -> InventoryRead<'lookup> {
        self.lookup(target, None)
    }

    fn lookup_parts<'lookup>(
        &'lookup self,
        target: &'lookup SessionId,
        deadline: Option<ClockInstant>,
    ) -> Vec<SessionInventoryPart<'lookup>> {
        vec![SessionInventoryPart {
            source: SessionInventorySource::ClaudeTerminal,
            observed: UNAVAILABLE,
            read: self.lookup(target, deadline),
        }]
    }
}

#[cfg(test)]
#[path = "recipient_terminal_inventory_test.rs"]
mod tests;
