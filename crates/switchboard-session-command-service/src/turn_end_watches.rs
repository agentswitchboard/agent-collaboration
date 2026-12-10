//! The command owner's own view of turn ends (R66, D37): one watcher per session it has been
//! asked about, on the log writer's live stream, telling the owner each `TurnEnded` the log
//! records. Whoever drives the agent (the Host's adapter) asks for a session to be watched;
//! the watches run on a task tracker the composer stops.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};

use switchboard_session_events::{SessionLiveChange, SessionLogWriter};
use switchboard_session_log::{SessionLogEventPayload, SessionLogKey};
use tokio::sync::{broadcast, mpsc};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::command_service::SessionCommandService;

/// Asks for a session's turn ends to be watched; asking again for a watched session does
/// nothing.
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
}

#[must_use]
pub fn turn_end_channel() -> (TurnEndWatches, TurnEndRequests) {
    let (requests, receiver) = mpsc::unbounded_channel();
    (
        TurnEndWatches { requests },
        TurnEndRequests { requests: receiver },
    )
}

impl TurnEndRequests {
    /// Starts one watcher per requested session on `tasks` until `shutdown`, so whoever stops
    /// the command owner can wait for every watcher.
    pub async fn run(
        mut self,
        service: SessionCommandService,
        writer: Arc<SessionLogWriter>,
        shutdown: CancellationToken,
        tasks: TaskTracker,
    ) {
        let watched: Arc<Mutex<BTreeSet<SessionLogKey>>> = Arc::default();
        loop {
            let session = tokio::select! {
                biased;
                () = shutdown.cancelled() => return,
                next = self.requests.recv() => match next {
                    Some(session) => session,
                    None => return,
                },
            };
            if !watched
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(session.clone())
            {
                continue;
            }
            tasks.spawn(watch_turn_ends(
                session,
                service.clone(),
                Arc::clone(&writer),
                Arc::clone(&watched),
                shutdown.clone(),
            ));
        }
    }
}

async fn watch_turn_ends(
    session: SessionLogKey,
    service: SessionCommandService,
    writer: Arc<SessionLogWriter>,
    watched: Arc<Mutex<BTreeSet<SessionLogKey>>>,
    shutdown: CancellationToken,
) {
    // A session with no log yet is watched again the next time the owner asks about it.
    if let Ok(Some(mut cut)) = writer.capture_head_and_subscribe(&session).await {
        loop {
            let change = tokio::select! {
                biased;
                () = shutdown.cancelled() => break,
                change = cut.changes.recv() => change,
            };
            match change {
                Ok(SessionLiveChange::Saved(event)) => {
                    if let SessionLogEventPayload::TurnEnded { turn_id, .. } = &event.record.payload
                    {
                        service.turn_ended(&session, turn_id).await;
                    }
                }
                Ok(_) => {}
                // A missed turn end still lets the next waiting prompt run if it may.
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    service.dispatch_waiting(&session).await;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    }
    watched
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&session);
}
