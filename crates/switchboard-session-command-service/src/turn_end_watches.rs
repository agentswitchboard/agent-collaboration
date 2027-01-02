//! The command owner's own view of each session it has been asked about: one watcher on the
//! log writer's live stream telling the owner each `TurnEnded` the log records (R66, D37), and,
//! when the hub is given, one watcher on the hub's typed items telling it the agent's output
//! (R62). Sessions with placed or waiting prompts are watched from the start; whoever
//! drives the agent (the Host's adapter) asks for any other session to be watched. The watches
//! run on a task tracker the composer stops.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};

use switchboard_session_events::{SessionLiveChange, SessionLogWriter, TypedItemsFollowPort};
use switchboard_session_log::{SessionLogEventPayload, SessionLogKey};
use switchboard_session_payloads::TurnId;
use tokio::sync::{broadcast, mpsc};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::agent_output_watch::watch_agent_output;
use crate::command_ports::PortCall;
use crate::command_service::SessionCommandService;

/// Asks for a session's turn ends and agent output to be watched; asking again for a session
/// already watched does nothing, and starts again whichever watcher has ended.
#[derive(Clone)]
pub struct TurnEndWatches {
    requests: mpsc::UnboundedSender<SessionLogKey>,
}

impl TurnEndWatches {
    pub fn watch(&self, session: &SessionLogKey) {
        let _sent = self.requests.send(session.clone());
    }
}

/// The receiving half, run once the command owner exists.
pub struct TurnEndRequests {
    requests: mpsc::UnboundedReceiver<SessionLogKey>,
    /// The hub whose typed items carry the agent's output; without it no output is watched.
    agent_output: Option<Arc<dyn TypedItemsFollowPort>>,
}

#[must_use]
pub fn turn_end_channel() -> (TurnEndWatches, TurnEndRequests) {
    let (requests, receiver) = mpsc::unbounded_channel();
    (
        TurnEndWatches { requests },
        TurnEndRequests {
            requests: receiver,
            agent_output: None,
        },
    )
}

type WatchedSessions = Arc<Mutex<BTreeSet<SessionLogKey>>>;

/// Whether `session` was not yet watched, marking it watched.
fn start_watching(watched: &WatchedSessions, session: &SessionLogKey) -> bool {
    watched
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(session.clone())
}

impl TurnEndRequests {
    /// Also watches each session's agent output on `hub`, so a placed prompt is seen at the
    /// agent once the agent answers it (R62).
    #[must_use]
    pub fn with_agent_output(mut self, hub: Arc<dyn TypedItemsFollowPort>) -> Self {
        self.agent_output = Some(hub);
        self
    }

    /// Starts the watchers of each requested session on `tasks` until `shutdown`, so whoever
    /// stops the command owner can wait for every watcher. First it watches every session the
    /// log holds a placed prompt for (R62): a prompt placed before this command owner started
    /// is seen at the agent's later output without any new command naming its session. When
    /// the log cannot be read then, those sessions are watched once the owner is asked about
    /// them, as every other session is.
    pub async fn run(
        mut self,
        service: SessionCommandService,
        writer: Arc<SessionLogWriter>,
        shutdown: CancellationToken,
        tasks: TaskTracker,
    ) {
        let watches = SessionWatches {
            service,
            writer,
            agent_output: self.agent_output.take(),
            turn_ends: Arc::default(),
            outputs: Arc::default(),
            shutdown,
            tasks,
        };
        let placed = tokio::select! {
            biased;
            () = watches.shutdown.cancelled() => return,
            placed = watches.writer.sessions_with_placed_prompts() => placed.unwrap_or_default(),
        };
        let waiting = tokio::select! {
            biased;
            () = watches.shutdown.cancelled() => return,
            waiting = watches.writer.sessions_with_waiting_prompts() => waiting.unwrap_or_default(),
        };
        for session in placed.into_iter().chain(waiting) {
            watches.start(session);
        }
        // Subscribe to directory changes after recovering the startup inventory.
        // The initial directory and authority reads include changes during the scan.
        watches.tasks.spawn(watch_recording(
            watches.service.clone(),
            watches.writer.clone(),
            watches.shutdown.clone(),
        ));
        loop {
            let session = tokio::select! {
                biased;
                () = watches.shutdown.cancelled() => return,
                next = self.requests.recv() => match next {
                    Some(session) => session,
                    None => return,
                },
            };
            watches.start(session);
        }
    }
}

/// What starting one session's watchers needs, and which sessions are watched now.
struct SessionWatches {
    service: SessionCommandService,
    writer: Arc<SessionLogWriter>,
    agent_output: Option<Arc<dyn TypedItemsFollowPort>>,
    turn_ends: WatchedSessions,
    outputs: WatchedSessions,
    shutdown: CancellationToken,
    tasks: TaskTracker,
}

impl SessionWatches {
    /// Starts whichever of `session`'s turn-end and agent-output watchers is not running.
    fn start(&self, session: SessionLogKey) {
        if start_watching(&self.turn_ends, &session) {
            self.tasks.spawn(watch_turn_ends(
                session.clone(),
                self.service.clone(),
                Arc::clone(&self.writer),
                Arc::clone(&self.turn_ends),
                self.shutdown.clone(),
            ));
        }
        if let Some(hub) = &self.agent_output
            && start_watching(&self.outputs, &session)
        {
            self.tasks.spawn(watch_agent_output(
                session,
                self.service.clone(),
                Arc::clone(hub),
                Arc::clone(&self.outputs),
                self.shutdown.clone(),
            ));
        }
    }
}

/// Take each wake under the command lock. A manual release that won the
/// lock already either cleared the wait or registered a fresh one.
async fn watch_recording(
    service: SessionCommandService,
    writer: Arc<SessionLogWriter>,
    shutdown: CancellationToken,
) {
    enum Wake {
        Authority,
        Recording,
        Directory,
    }
    let mut bindings = tokio::select! {
        () = shutdown.cancelled() => return,
        subscription = service.core.directory.binding_changes() => subscription,
    };
    // Check any record that changed before the subscription was installed.
    let mut initial = bindings.is_some();
    let mut ready = service.core.gate.ready_changes();
    // A reconnect can precede the listener's first poll. Each waiting
    // owner remembers which ready snapshot it already checked.
    ready.mark_changed();
    loop {
        let (sessions, wake) = tokio::select! {
            () = shutdown.cancelled() => return,
            changed = async {
                if initial { return Ok(()); }
                match &mut bindings {
                    Some(changes) => changes.changed().await,
                    None => std::future::pending().await,
                }
            } => {
                initial = false;
                if changed.is_err() { bindings = None; continue; }
                (service.core.every_owner().into_iter().map(|(key, _)| key).collect(), Wake::Directory)
            }
            changed = ready.changed() => {
                if changed.is_err() { return; }
                (service.core.every_owner().into_iter().map(|(key, _)| key).collect(), Wake::Authority)
            }
            sessions = writer.recording_wakes() => {
                if sessions.is_empty() { return; }
                (sessions, Wake::Recording)
            }
        };
        for session in sessions {
            let owner = service.core.owner(&session);
            let mut state = tokio::select! {
                biased;
                () = shutdown.cancelled() => return,
                state = owner.lock() => state,
            };
            if match wake {
                Wake::Authority => state.gate.authority_wait.is_some(),
                Wake::Directory => state.gate.awaiting_record,
                Wake::Recording => writer.take_recording_wake(&session),
            } {
                service.dispatch_waiting_locked(&mut state, &session).await;
            }
        }
    }
}

async fn has_log_for_watch(
    writer: &SessionLogWriter,
    session: &SessionLogKey,
    shutdown: &CancellationToken,
) -> bool {
    tokio::select! {
        biased;
        () = shutdown.cancelled() => false,
        head = writer.head_after_first_save(session, |_| true) => matches!(head, Ok(Some(_))),
    }
}

type PendingSettlement = (TurnId, PortCall<'static, ()>);

async fn settled_turn(pending: &mut Option<PendingSettlement>) -> TurnId {
    let Some((turn, signal)) = pending else {
        return std::future::pending().await;
    };
    signal.await;
    turn.clone()
}

async fn watch_turn_ends(
    session: SessionLogKey,
    service: SessionCommandService,
    writer: Arc<SessionLogWriter>,
    watched: WatchedSessions,
    shutdown: CancellationToken,
) {
    // Subscribe before reconciling so a concurrent end cannot fall between the two.
    let subscription = writer.subscribe_live(&session).map(|live| live.changes);
    #[cfg(feature = "test-support")]
    if subscription.is_ok() {
        service.core.step(crate::CommandStep::TurnEndSubscribed);
    }
    if let Ok(mut changes) = subscription {
        if !has_log_for_watch(&writer, &session, &shutdown).await {
            // A post-save request could have been coalesced during the head read.
            // Unregister before rechecking so either that request or this task wins.
            watched
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&session);
            if !has_log_for_watch(&writer, &session, &shutdown).await
                || !start_watching(&watched, &session)
            {
                return;
            }
        }
        service
            .observe_turn_ends(&session, &mut changes, &shutdown)
            .await;
    }
    watched
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&session);
}

impl SessionCommandService {
    pub(crate) async fn observe_turn_ends(
        &self,
        session: &SessionLogKey,
        changes: &mut broadcast::Receiver<switchboard_session_events::SessionLiveEntry>,
        shutdown: &CancellationToken,
    ) {
        // The service has released the command lock before we subscribe.
        // Keep one owned future across unrelated log events, never a detached task.
        let subscribe = |turn: TurnId| {
            let signal = self.core.agent.subscribe_turn_settled(session, &turn)?;
            Some((turn, signal))
        };
        let mut pending_settlement = self
            .dispatch_waiting_awaiting_settlement(session)
            .await
            .and_then(subscribe);
        loop {
            let change = tokio::select! {
                biased;
                () = shutdown.cancelled() => break,
                settled = settled_turn(&mut pending_settlement) => {
                    pending_settlement = None;
                    // Re-read the ending under the lock so an outside cancellation
                    // parks the queue. A closed or premature signal must not spin.
                    if let Some(next) = self.turn_ended_awaiting_settlement(session, &settled).await
                        && next != settled
                    {
                        pending_settlement = subscribe(next);
                    }
                    continue;
                }
                change = changes.recv() => change,
            };
            match change {
                Ok(entry) => {
                    if let SessionLiveChange::Saved(event) = entry.change()
                        && let SessionLogEventPayload::TurnEnded { turn_id, .. } =
                            &event.record.payload
                    {
                        pending_settlement = self
                            .turn_ended_awaiting_settlement(session, turn_id)
                            .await
                            .and_then(subscribe);
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    pending_settlement = self
                        .dispatch_waiting_awaiting_settlement(session)
                        .await
                        .and_then(subscribe);
                    self.recheck_pending_switch_after_lag(session).await;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    }
}

#[cfg(test)]
#[path = "turn_end_watches_test.rs"]
mod tests;
