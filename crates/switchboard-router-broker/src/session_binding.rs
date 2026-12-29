//! One consistent snapshot and ordered suffix per daemon. Missing credentials
//! withdraw the matching session, while an unreadable store fences the feed.
use crate::{
    broker_wire::{Binding, FeedRefusal, WorkspaceBindingBrokerEvent as Event},
    daemon_peer_registry::DaemonPeerRegistry,
};
use router_clock::{ClockInstant, RuntimeClock};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use switchboard_session_registration::{
    BindingChange, RegisteredWorkspace, StoredSessionReadDirectory,
};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use workspace_ids::MachineId;

const INITIAL_RETRY_BACKOFF: Duration = Duration::from_secs(1);
const MAX_RETRY_BACKOFF: Duration = Duration::from_secs(30);
const MAX_ROWS: usize = 16_384;
const QUEUE: usize = 256;
const TARGET: usize = 200_000;
type Table = BTreeMap<String, Binding>;

pub struct SessionBindingHub {
    epoch: Uuid,
    machine: MachineId,
    organization: String,
    clock: Arc<dyn RuntimeClock>,
    state: Mutex<FeedState>,
    #[cfg(any(test, feature = "fixture-broker"))]
    published: tokio::sync::Notify,
    #[cfg(test)]
    builds: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    refreshes: std::sync::atomic::AtomicUsize,
}

#[derive(Debug, Eq, PartialEq)]
enum PublishOutcome {
    Continue,
    RevisionExhausted,
    LockPoisoned,
}

struct FeedState {
    revision: u64,
    exhausted: bool,
    rows: Option<Table>,
    changes: broadcast::Sender<Event>,
    fence: CancellationToken,
}
impl FeedState {
    fn new() -> Self {
        Self {
            revision: 1,
            exhausted: false,
            rows: None,
            changes: broadcast::channel(QUEUE).0,
            fence: CancellationToken::new(),
        }
    }
    fn invalidate(&mut self) -> PublishOutcome {
        self.fence.cancel();
        self.fence = CancellationToken::new();
        self.rows = None;
        self.changes = broadcast::channel(QUEUE).0;
        // A later snapshot is a different history, even without another delta.
        match self.revision.checked_add(1) {
            Some(next) => {
                self.revision = next;
                PublishOutcome::Continue
            }
            None => {
                self.exhausted = true;
                PublishOutcome::RevisionExhausted
            }
        }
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
        let key = binding.session_id.clone();
        if result.insert(key, binding).is_some() {
            return None;
        }
    }
    Some(result)
}

impl SessionBindingHub {
    pub fn new(registry: &DaemonPeerRegistry) -> Self {
        Self {
            clock: Arc::clone(&registry.clock),
            epoch: registry.epoch(),
            machine: registry.machine().clone(),
            organization: registry.organization().to_string(),
            state: Mutex::new(FeedState::new()),
            #[cfg(any(test, feature = "fixture-broker"))]
            published: tokio::sync::Notify::new(),
            #[cfg(test)]
            builds: Default::default(),
            #[cfg(test)]
            refreshes: Default::default(),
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
        let mut changes = directory.subscribe_commits().await;
        let mut retry_backoff = INITIAL_RETRY_BACKOFF;
        let mut rebuild = true;
        loop {
            #[cfg(test)]
            self.refreshes
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let pending = directory.take_binding_change(&mut changes).await;
            let update = if rebuild {
                BindingChange::FullRebuild
            } else {
                pending
            };
            let outcome = match update {
                BindingChange::FullRebuild => {
                    #[cfg(test)]
                    self.builds
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    self.publish(
                        directory
                            .registered_workspaces(&self.machine, &self.organization)
                            .await
                            .and_then(table),
                    )
                }
                BindingChange::Sessions(ids) => {
                    let fresh = self.resolve_changes(&directory, &ids).await;
                    self.publish_batch(fresh, &ids)
                }
            };
            let unavailable = self.state.lock().is_ok_and(|state| state.rows.is_none());
            #[cfg(any(test, feature = "fixture-broker"))]
            self.published.notify_one();
            if outcome != PublishOutcome::Continue {
                use std::io::Write as _;
                let _ = writeln!(
                    std::io::stderr(),
                    "ERROR session binding feed parked: {outcome:?}"
                );
                // Park until Host shutdown without ever reopening this epoch.
                shutdown.cancelled().await;
                return;
            }
            let retry_at = if unavailable {
                let deadline = self.clock.monotonic_now().after(retry_backoff);
                retry_backoff = (retry_backoff * 2).min(MAX_RETRY_BACKOFF);
                Some(deadline)
            } else {
                retry_backoff = INITIAL_RETRY_BACKOFF;
                None
            };
            tokio::select! {
                biased;
                () = shutdown.cancelled() => break,
                result = changes.changed() => {
                    if result.is_err() { break; }
                    rebuild = unavailable;
                    retry_backoff = INITIAL_RETRY_BACKOFF;
                }
                () = sleep_until_if(self.clock.as_ref(), retry_at) => { rebuild = true; }
            }
        }
        self.publish(None);
    }

    async fn resolve_changes(
        &self,
        directory: &StoredSessionReadDirectory,
        ids: &[workspace_ids::SessionId],
    ) -> Option<Table> {
        let mut fresh = Vec::with_capacity(ids.len());
        for id in ids {
            fresh.extend(
                directory
                    .registered_workspace_for_session(&self.machine, &self.organization, id)
                    .await?,
            );
        }
        table(fresh)
    }

    fn publish(&self, fresh: Option<Table>) -> PublishOutcome {
        self.publish_batch(fresh, &[])
    }

    fn publish_batch(
        &self,
        fresh: Option<Table>,
        ids: &[workspace_ids::SessionId],
    ) -> PublishOutcome {
        let Ok(mut state) = self.state.lock() else {
            return PublishOutcome::LockPoisoned;
        };
        if state.exhausted {
            return PublishOutcome::RevisionExhausted;
        }
        let Some(fresh) = fresh else {
            return state.invalidate();
        };
        let mut retained = None;
        if let Some(mut previous) = state.rows.take() {
            if !ids.is_empty() {
                let affected = ids
                    .iter()
                    .filter_map(|id| previous.remove_entry(id.as_str()))
                    .collect();
                retained = Some(previous);
                previous = affected;
                if retained
                    .as_ref()
                    .is_some_and(|rows| rows.len() + fresh.len() > MAX_ROWS)
                {
                    return state.invalidate();
                }
            }
            let changed = fresh
                .iter()
                .filter(|(key, value)| previous.get(*key) != Some(*value))
                .map(|(_, value)| value.clone());
            let withdrawn = previous
                .iter()
                .filter(|(key, old)| {
                    fresh.get(*key).is_none_or(|new| {
                        new.endpoint_id != old.endpoint_id || new.service_id != old.service_id
                    })
                })
                .map(|(_, value)| Binding {
                    workspace_id: None,
                    ..value.clone()
                });
            for binding in changed.chain(withdrawn) {
                let Some(revision) = state.revision.checked_add(1) else {
                    return state.invalidate();
                };
                state.revision = revision;
                let _ = state.changes.send(Event::BindingChanged {
                    broker_epoch: self.epoch,
                    revision,
                    binding,
                });
            }
        }
        state.rows = Some(if let Some(mut rows) = retained {
            rows.extend(fresh);
            rows
        } else {
            fresh
        });
        PublishOutcome::Continue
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

async fn sleep_until_if(clock: &dyn RuntimeClock, deadline: Option<ClockInstant>) {
    match deadline {
        Some(at) => clock.sleep_until(at).await,
        None => std::future::pending().await,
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
