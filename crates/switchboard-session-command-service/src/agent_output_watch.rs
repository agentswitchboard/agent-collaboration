//! The command owner's view of the agent's output (R62): one watcher per session, on the
//! hub's typed items, telling the owner each agent output item and its turn and place, so a
//! placed prompt is seen at the agent only once the agent answered it.
//!
//! The hub is the one allocator of item places, the same count the Router's own user message
//! took its place from (B1), so an output's place says whether it came after a steered
//! prompt. Each attach starts with the snapshot, so output the hub placed before the watcher
//! joined is still told; a reset or a lagging reader attaches again. Every attach first tells
//! the owner the view it attached to, so prompts placed before a restart are awaited again and
//! no steer is matched against a place of the view's old numbering.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};

use switchboard_session_events::{
    ProviderSessionEventHub, TypedItemChange, hub_session_for_log_key,
};
use switchboard_session_log::SessionLogKey;
use switchboard_session_payloads::{Item, ItemBody};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::command_service::SessionCommandService;

/// Watches `session`'s agent output until shutdown or until the hub no longer holds it; the
/// session is then watched again the next time the owner asks about it. A stored session this
/// Router run has not loaded yet is followed from its empty view, so a prompt placed before a
/// restart is seen at the output its session gives once it runs again.
pub(crate) async fn watch_agent_output(
    session: SessionLogKey,
    service: SessionCommandService,
    hub: Arc<ProviderSessionEventHub>,
    watched: Arc<Mutex<BTreeSet<SessionLogKey>>>,
    shutdown: CancellationToken,
) {
    if let Some(hub_session) = hub_session_for_log_key(&session) {
        while let Ok(attachment) = hub.follow_typed_items(hub_session.clone()).await {
            service
                .agent_output_attached(&session, &attachment.snapshot.items)
                .await;
            for item in &attachment.snapshot.items {
                tell_agent_output(&service, &session, item).await;
            }
            if !follow_changes(&service, &session, attachment.receiver, &shutdown).await {
                break;
            }
        }
    }
    watched
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&session);
}

/// Tells the owner each newly placed agent output until shutdown (`false`) or until the view
/// must be attached again (`true`).
async fn follow_changes(
    service: &SessionCommandService,
    session: &SessionLogKey,
    mut changes: broadcast::Receiver<TypedItemChange>,
    shutdown: &CancellationToken,
) -> bool {
    loop {
        let change = tokio::select! {
            biased;
            () = shutdown.cancelled() => return false,
            change = changes.recv() => change,
        };
        match change {
            Ok(TypedItemChange::Placed(item)) => tell_agent_output(service, session, &item).await,
            Ok(TypedItemChange::Updated(_) | TypedItemChange::Completed(_)) => {}
            // A reset numbers the view afresh: attaching again anchors every steer anew.
            Ok(TypedItemChange::Reset { .. })
            | Err(broadcast::error::RecvError::Lagged(_) | broadcast::error::RecvError::Closed) => {
                return true;
            }
        }
    }
}

/// Agent output is an assistant item on a turn; the user's and the session's items are not.
async fn tell_agent_output(service: &SessionCommandService, session: &SessionLogKey, item: &Item) {
    if let (ItemBody::Assistant { .. }, Some(turn)) = (&item.body, &item.turn) {
        service.agent_output_placed(session, turn, item.order).await;
    }
}
