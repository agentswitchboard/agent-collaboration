//! One enrolled machine and signed-in person, fed only by the existing machine link.
use crate::broker_wire::AuthorityBrokerFrame as Frame;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use central_link_protocol::ticket_authority_feed::{
    AuthorityDelta, AuthorityFloor, MAX_AUTHORITY_FLOORS_PER_CHUNK, MAX_PUBLISHED_TICKET_KEYS,
    PublishedKeyState, PublishedTicketKey, RevocationPush, RevocationSyncChunk,
    RevocationSyncReady, TicketAuthorityRefusal, TicketAuthorityRefused,
};
use fleet_signin::ticket_authority::TicketAuthorityTable;
use std::{
    collections::VecDeque,
    sync::{Mutex, PoisonError},
};
use switchboard_ticket_authority::{AuthorityChange, AuthorityObserver};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use workspace_capability_ticket::KeyState;
use workspace_ids::{MachineId, PersonId, TicketAuthoritySyncId};

const QUEUE_CAPACITY: usize = 256;
const CHUNK_BYTES: usize = 200_000;

pub struct AuthorityProjectionHub {
    machine: MachineId,
    person: PersonId,
    ready: Mutex<Option<Projection>>,
}

struct Projection {
    table: TicketAuthorityTable,
    durable_seq: u64,
    subscribers: Vec<Subscriber>,
}

struct Subscriber {
    tx: mpsc::Sender<AuthorityDelta>,
    fence: CancellationToken,
}

impl Drop for Subscriber {
    fn drop(&mut self) {
        self.fence.cancel();
    }
}

pub(crate) struct AuthoritySubscription {
    sync_id: TicketAuthoritySyncId,
    durable_seq: u64,
    chunks: VecDeque<Frame>,
    rx: mpsc::Receiver<AuthorityDelta>,
    pub(crate) fence: CancellationToken,
    stream_seq: u64,
    phase: Phase,
}

enum Phase {
    Snapshot,
    CatchUp(usize),
    Live,
}

fn visible(table: &TicketAuthorityTable, person: &PersonId, floor: &AuthorityFloor) -> bool {
    match floor {
        AuthorityFloor::Organization { .. } => true,
        AuthorityFloor::Person { person_id, .. } | AuthorityFloor::Membership { person_id, .. } => {
            person_id == person
        }
        AuthorityFloor::Allowance { workspace_id, .. } => {
            table.membership(person, workspace_id).is_some()
        }
    }
}

impl AuthorityObserver for AuthorityProjectionHub {
    fn observe(&self, change: AuthorityChange<'_>) {
        let mut ready = self.ready.lock().unwrap_or_else(PoisonError::into_inner);
        match change {
            AuthorityChange::Unavailable => *ready = None,
            AuthorityChange::Ready { table, durable_seq } => {
                *ready = Some(Projection {
                    table: table.clone(),
                    durable_seq,
                    subscribers: Vec::new(),
                });
            }
            AuthorityChange::Push(delta) => {
                // Catch-up before upstream Ready is already included in that snapshot.
                let Some(state) = ready.as_mut() else { return };
                if state.apply(&self.person, delta).is_err() {
                    *ready = None;
                }
            }
        }
    }
}

impl Projection {
    fn broadcast(&mut self, delta: &AuthorityDelta) {
        // Removing a full queue cancels its out-of-band fence even when no slot remains.
        self.subscribers
            .retain(|s| s.tx.try_send(delta.clone()).is_ok());
    }

    fn apply(&mut self, person: &PersonId, delta: &AuthorityDelta) -> Result<(), ()> {
        let expand = match delta {
            AuthorityDelta::Floor {
                floor:
                    AuthorityFloor::Membership {
                        person_id,
                        workspace_id,
                        ..
                    },
            } if person_id == person && self.table.membership(person, workspace_id).is_none() => {
                self.table
                    .allowance(workspace_id)
                    .map(|a| AuthorityFloor::Allowance {
                        workspace_id: workspace_id.clone(),
                        allowance_generation: a.allowance_generation,
                        active: a.active,
                    })
            }
            _ => None,
        };
        self.table.apply_delta(delta).map_err(|_| ())?;
        if let AuthorityDelta::Floor { floor } = delta
            && !visible(&self.table, person, floor)
        {
            return Ok(());
        }
        self.broadcast(delta);
        // A previously hidden allowance may predate the first visible membership.
        if let Some(floor) = expand {
            self.broadcast(&AuthorityDelta::Floor { floor });
        }
        Ok(())
    }
}

impl AuthorityProjectionHub {
    pub(crate) fn serves(&self, machine: &MachineId) -> bool {
        &self.machine == machine
    }
    pub fn new(machine: MachineId, person: PersonId) -> Self {
        Self {
            machine,
            person,
            ready: Mutex::new(None),
        }
    }

    pub(crate) fn subscribe(
        &self,
        machine: Uuid,
        sync_id: TicketAuthoritySyncId,
    ) -> Result<AuthoritySubscription, TicketAuthorityRefusal> {
        if machine.to_string() != self.machine.as_str() {
            return Err(TicketAuthorityRefusal::NotPermitted {});
        }
        let (tx, rx) = mpsc::channel(QUEUE_CAPACITY);
        let fence = CancellationToken::new();
        let (table, durable_seq) = {
            let mut ready = self.ready.lock().unwrap_or_else(PoisonError::into_inner);
            let state = ready
                .as_mut()
                .ok_or(TicketAuthorityRefusal::Unavailable {})?;
            state.subscribers.retain(|s| !s.tx.is_closed());
            state.subscribers.push(Subscriber {
                tx,
                fence: fence.clone(),
            });
            (state.table.clone(), state.durable_seq)
        };
        // Encode outside the critical section. Every later push is already queued.
        let chunks = snapshot(&table, &self.person, &sync_id, durable_seq)
            .ok_or(TicketAuthorityRefusal::Unavailable {})?;
        Ok(AuthoritySubscription {
            sync_id,
            durable_seq,
            chunks,
            rx,
            fence,
            stream_seq: 0,
            phase: Phase::Snapshot,
        })
    }
}

fn published_keys(table: &TicketAuthorityTable) -> Option<Vec<PublishedTicketKey>> {
    let keys = table.key_set().ok()?;
    if keys.len() > MAX_PUBLISHED_TICKET_KEYS {
        return None;
    }
    keys.iter()
        .map(|key| {
            Some(PublishedTicketKey {
                kid: key.kid().to_string().parse().ok()?,
                lifecycle: match key.state() {
                    KeyState::Active => PublishedKeyState::Active,
                    KeyState::Grace => PublishedKeyState::Grace,
                    KeyState::Staged => PublishedKeyState::Staged,
                    KeyState::Retired | KeyState::Revoked => return None,
                },
                public_key: URL_SAFE_NO_PAD.encode(key.public_key()),
            })
        })
        .collect()
}

fn snapshot(
    table: &TicketAuthorityTable,
    person: &PersonId,
    sync_id: &TicketAuthoritySyncId,
    durable_seq: u64,
) -> Option<VecDeque<Frame>> {
    let mut floors = table
        .floors()
        .filter(|f| visible(table, person, f))
        .peekable();
    let mut keys = published_keys(table)?;
    let mut chunks = VecDeque::new();
    loop {
        let mut page = Vec::new();
        // Reserve space for the envelope, counters and separators. Also check the exact frame.
        let mut size = 512 + serde_json::to_vec(&keys).ok()?.len();
        while page.len() < MAX_AUTHORITY_FLOORS_PER_CHUNK {
            let Some(floor) = floors.peek() else { break };
            size += serde_json::to_vec(floor).ok()?.len() + 1;
            if size > CHUNK_BYTES {
                break;
            }
            page.push(floors.next()?);
        }
        let last = floors.peek().is_none();
        if !last && page.is_empty() {
            return None;
        }
        let frame = Frame::SyncChunk {
            frame: RevocationSyncChunk {
                sync_id: sync_id.clone(),
                snapshot_seq: durable_seq,
                chunk_index: u32::try_from(chunks.len()).ok()?,
                is_last_chunk: last,
                ticket_keys: std::mem::take(&mut keys),
                floors: page,
            },
        };
        if serde_json::to_vec(&frame).ok()?.len() > CHUNK_BYTES {
            return None;
        }
        chunks.push_back(frame);
        if last {
            return Some(chunks);
        }
    }
}

pub(crate) fn refusal(sync_id: TicketAuthoritySyncId, reason: TicketAuthorityRefusal) -> Frame {
    Frame::Refused {
        frame: TicketAuthorityRefused { sync_id, reason },
    }
}

impl AuthoritySubscription {
    pub(crate) fn unavailable(&self) -> Frame {
        refusal(self.sync_id.clone(), TicketAuthorityRefusal::Unavailable {})
    }

    pub(crate) async fn next(&mut self) -> Frame {
        if self.fence.is_cancelled() {
            return self.unavailable();
        }
        if let Some(frame) = self.chunks.pop_front() {
            return frame;
        }
        if matches!(self.phase, Phase::Snapshot) {
            self.phase = Phase::CatchUp(self.rx.len());
        }
        match &mut self.phase {
            Phase::CatchUp(0) => {
                self.phase = Phase::Live;
                return Frame::Ready {
                    frame: RevocationSyncReady {
                        sync_id: self.sync_id.clone(),
                        last_stream_seq: self.stream_seq,
                        ready_durable_seq: self.durable_seq,
                    },
                };
            }
            Phase::CatchUp(remaining) => *remaining -= 1,
            Phase::Live => (),
            Phase::Snapshot => return self.unavailable(),
        }
        let delta = tokio::select! {
            biased;
            () = self.fence.cancelled() => return self.unavailable(),
            next = self.rx.recv() => match next {Some(d) => d, None => return self.unavailable()},
        };
        let Some(seq) = self.stream_seq.checked_add(1) else {
            return self.unavailable();
        };
        self.stream_seq = seq;
        Frame::Push {
            frame: RevocationPush {
                sync_id: self.sync_id.clone(),
                stream_seq: seq,
                delta,
            },
        }
    }
}

#[cfg(test)]
#[path = "authority_projection_test.rs"]
mod tests;
