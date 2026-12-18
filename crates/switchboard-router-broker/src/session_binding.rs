//! One consistent snapshot and ordered suffix per daemon. Missing credentials
//! withdraw the matching session, while an unreadable store fences the feed.
use crate::{
    broker_wire::{Binding, FeedRefusal, WorkspaceBindingBrokerEvent as Event},
    daemon_peer_registry::DaemonPeerRegistry,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use switchboard_session_registration::{RegisteredWorkspace, StoredSessionReadDirectory};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use workspace_ids::MachineId;

const MAX_ROWS: usize = 16_384;
const QUEUE: usize = 256;
const TARGET: usize = 200_000;
type Table = BTreeMap<(String, String, String), Binding>;

pub struct SessionBindingHub {
    epoch: Uuid,
    machine: MachineId,
    organization: String,
    state: Mutex<FeedState>,
    #[cfg(feature = "fixture-broker")]
    published: tokio::sync::Notify,
}
struct FeedState {
    revision: u64,
    rows: Option<Table>,
    changes: broadcast::Sender<Event>,
    fence: CancellationToken,
}
impl FeedState {
    fn new() -> Self {
        Self {
            revision: 1,
            rows: None,
            changes: broadcast::channel(QUEUE).0,
            fence: CancellationToken::new(),
        }
    }
    fn invalidate(&mut self) {
        self.fence.cancel();
        self.fence = CancellationToken::new();
        self.rows = None;
        self.changes = broadcast::channel(QUEUE).0;
    }
}

pub(crate) struct BindingSubscription {
    pub(crate) snapshot: Vec<Event>,
    changes: broadcast::Receiver<Event>,
    pub(crate) fence: CancellationToken,
}
impl BindingSubscription {
    pub(crate) async fn next(&mut self) -> Result<Event, FeedRefusal> {
        if self.fence.is_cancelled() {
            return Err(FeedRefusal::Unavailable);
        }
        self.changes
            .recv()
            .await
            .map_err(|_| FeedRefusal::Unavailable)
    }
}
fn table(rows: Vec<RegisteredWorkspace>) -> Option<Table> {
    if rows.len() > MAX_ROWS {
        return None;
    }
    let mut result = Table::new();
    for row in rows {
        let binding = Binding {
            workspace_id: Some(row.workspace_id.as_str().parse().ok()?),
            attachment_generation: row.attachment_generation,
            service_id: row.service_id,
            endpoint_id: row.endpoint_id,
            session_id: row.session_id,
        };
        let key = (
            binding.service_id.clone(),
            binding.endpoint_id.clone(),
            binding.session_id.clone(),
        );
        if result.insert(key, binding).is_some() {
            return None;
        }
    }
    Some(result)
}

impl SessionBindingHub {
    pub fn new(registry: &DaemonPeerRegistry) -> Self {
        Self {
            epoch: registry.epoch(),
            machine: registry.machine().clone(),
            organization: registry.organization().to_string(),
            state: Mutex::new(FeedState::new()),
            #[cfg(feature = "fixture-broker")]
            published: tokio::sync::Notify::new(),
        }
    }

    /// Let a fixture connect after the first store read, without racing startup.
    #[cfg(feature = "fixture-broker")]
    pub async fn wait_for_fixture_publication(&self) {
        self.published.notified().await;
    }

    pub async fn run(
        &self,
        directory: Arc<StoredSessionReadDirectory>,
        shutdown: CancellationToken,
    ) {
        let (mut sessions, mut credentials) = directory.subscribe_commits().await;
        loop {
            let fresh = directory
                .registered_workspaces(&self.machine, &self.organization)
                .await
                .and_then(table);
            self.publish(fresh);
            #[cfg(feature = "fixture-broker")]
            self.published.notify_one();
            tokio::select! {
                biased;
                () = shutdown.cancelled() => break,
                result = sessions.changed() => if result.is_err() { break },
                result = credentials.changed() => if result.is_err() { break },
            }
        }
        self.publish(None);
    }

    fn publish(&self, fresh: Option<Table>) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let Some(fresh) = fresh else {
            state.invalidate();
            return;
        };
        if let Some(previous) = state.rows.take() {
            let changed = fresh
                .iter()
                .filter(|(key, value)| previous.get(*key) != Some(*value))
                .map(|(_, value)| value.clone());
            let withdrawn = previous
                .iter()
                .filter(|(key, _)| !fresh.contains_key(*key))
                .map(|(_, value)| Binding {
                    workspace_id: None,
                    ..value.clone()
                });
            for binding in changed.chain(withdrawn) {
                let Some(revision) = state.revision.checked_add(1) else {
                    state.invalidate();
                    return;
                };
                state.revision = revision;
                let _ = state.changes.send(Event::BindingChanged {
                    broker_epoch: self.epoch,
                    revision,
                    binding,
                });
            }
        }
        state.rows = Some(fresh);
    }

    pub(crate) fn subscribe(&self, machine: Uuid) -> Result<BindingSubscription, FeedRefusal> {
        if machine.to_string() != self.machine.as_str() {
            return Err(FeedRefusal::ScopeMismatch);
        }
        let (revision, bindings, changes, fence) = {
            let state = self.state.lock().map_err(|_| FeedRefusal::Unavailable)?;
            let rows = state.rows.as_ref().ok_or(FeedRefusal::Unavailable)?;
            (
                state.revision,
                rows.values().cloned().collect::<Vec<_>>(),
                state.changes.subscribe(),
                state.fence.clone(),
            )
        };
        let snapshot = chunks(self.epoch, revision, bindings)?;
        Ok(BindingSubscription {
            snapshot,
            changes,
            fence,
        })
    }
}

fn chunks(
    broker_epoch: Uuid,
    revision: u64,
    rows: Vec<Binding>,
) -> Result<Vec<Event>, FeedRefusal> {
    let mut chunks = Vec::new();
    let mut batch = Vec::new();
    // Reserve a fixed upper bound for all envelope fields, including u64 and u32 decimal digits.
    const ENVELOPE: usize = 256;
    let mut size = ENVELOPE;
    let chunk = |index: usize, bindings, last| -> Result<Event, FeedRefusal> {
        let frame = Event::SnapshotChunk {
            broker_epoch,
            revision,
            chunk_index: u32::try_from(index).map_err(|_| FeedRefusal::Unavailable)?,
            last,
            bindings,
        };
        if serde_json::to_vec(&frame)
            .map_err(|_| FeedRefusal::Unavailable)?
            .len()
            > TARGET
        {
            return Err(FeedRefusal::Unavailable);
        }
        Ok(frame)
    };
    for binding in rows {
        let len = serde_json::to_vec(&binding)
            .map_err(|_| FeedRefusal::Unavailable)?
            .len()
            + 1;
        if len > TARGET - ENVELOPE {
            return Err(FeedRefusal::Unavailable);
        }
        if batch.len() == 256 || size + len > TARGET {
            chunks.push(chunk(chunks.len(), std::mem::take(&mut batch), false)?);
            size = ENVELOPE;
        }
        batch.push(binding);
        size += len;
    }
    chunks.push(chunk(chunks.len(), batch, true)?);
    Ok(chunks)
}

#[cfg(test)]
#[path = "session_binding_test.rs"]
mod tests;
