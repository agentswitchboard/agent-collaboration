//! One current daemon per enrollment. Only the generation counter survives restart.
use crate::{
    broker_wire::{
        Algorithm, BrokerPeerRecord, FeedRefusal, PeerDirectoryBrokerEvent as Event,
        RegistrationReply,
    },
    peer_pop,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use router_clock::{ClockInstant, RuntimeClock};
use std::{
    future::Future,
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use switchboard_machine_core_store::{DaemonPeerGenerationStore, GenerationError};
use tokio::sync::{Mutex as AsyncMutex, broadcast};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use workspace_capability_ticket::OrganizationId;
use workspace_ids::MachineId;

pub const LEASE_TTL_MS: u64 = 300_000;
const RENEW_AFTER: Duration = Duration::from_millis(LEASE_TTL_MS / 2);
const CHALLENGE_MS: u64 = 5_000;

pub trait DaemonPeerGenerationPort: Send {
    fn allocate_next_generation<'a>(
        &'a mut self,
        machine: &'a MachineId,
        now_ms: i64,
    ) -> Pin<Box<dyn Future<Output = Result<u64, GenerationError>> + Send + 'a>>;
}
impl DaemonPeerGenerationPort for DaemonPeerGenerationStore {
    fn allocate_next_generation<'a>(
        &'a mut self,
        machine: &'a MachineId,
        now_ms: i64,
    ) -> Pin<Box<dyn Future<Output = Result<u64, GenerationError>> + Send + 'a>> {
        Box::pin(self.allocate_next_generation(machine, now_ms))
    }
}

impl DaemonPeerGenerationPort
    for Arc<AsyncMutex<switchboard_machine_core_store::MachineLocalStore>>
{
    fn allocate_next_generation<'a>(
        &'a mut self,
        machine: &'a MachineId,
        now_ms: i64,
    ) -> Pin<Box<dyn Future<Output = Result<u64, GenerationError>> + Send + 'a>> {
        Box::pin(async move {
            self.lock()
                .await
                .allocate_daemon_generation(machine, now_ms)
                .await
        })
    }
}

pub struct DaemonPeerRegistry {
    machine: MachineId,
    machine_uuid: Uuid,
    organization: OrganizationId,
    epoch: Uuid,
    pub(crate) clock: Arc<dyn RuntimeClock>,
    allocator: AsyncMutex<Box<dyn DaemonPeerGenerationPort>>,
    directory: Mutex<Directory>,
}

#[derive(Clone)]
enum Change {
    Identity(BrokerPeerRecord),
    Renewal {
        generation: u64,
        key: Uuid,
        expires: u64,
    },
    Withdrawn,
}

struct Directory {
    active: Option<ActivePeer>,
    events: broadcast::Sender<Change>,
}

struct ActivePeer {
    entry: BrokerPeerRecord,
    expires: ClockInstant,
    replaced: CancellationToken,
}

impl Directory {
    fn withdraw(&mut self) {
        if let Some(old) = self.active.take() {
            old.replaced.cancel();
            let _ = self.events.send(Change::Withdrawn);
        }
    }
}

pub(crate) struct DirectorySubscription {
    pub(crate) snapshot: Event,
    events: broadcast::Receiver<Change>,
    machine: Uuid,
    epoch: Uuid,
    cursor: u64,
}

impl DirectorySubscription {
    pub(crate) async fn next(&mut self) -> Result<Event, FeedRefusal> {
        let change = self
            .events
            .recv()
            .await
            .map_err(|_| FeedRefusal::Unavailable)?;
        self.cursor = self.cursor.checked_add(1).ok_or(FeedRefusal::Unavailable)?;
        let (broker_epoch, cursor, machine_id) = (self.epoch, self.cursor, self.machine);
        Ok(match change {
            Change::Identity(entry) => Event::PeerIdentityChanged {
                broker_epoch,
                cursor,
                entry,
            },
            Change::Renewal {
                generation,
                key,
                expires,
            } => Event::PeerLeaseRenewed {
                broker_epoch,
                cursor,
                machine_id,
                serving_generation: generation,
                identity_key_id: key,
                not_after_unix_ms: expires,
            },
            Change::Withdrawn => Event::PeerWithdrawn {
                broker_epoch,
                cursor,
                machine_id,
            },
        })
    }
}

fn lowercase_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

pub(crate) struct Challenge {
    nonce: [u8; 32],
    key: Box<[u8; 1952]>,
    addr: SocketAddr,
    deadline: ClockInstant,
}
impl Challenge {
    pub(crate) fn reply(&self) -> RegistrationReply {
        RegistrationReply::Challenge {
            nonce_hex: lowercase_hex(&self.nonce),
            expires_after_ms: CHALLENGE_MS,
        }
    }
}

fn fresh_id(now_ms: u64) -> Result<Uuid, FeedRefusal> {
    if now_ms >= 1 << 48 {
        return Err(FeedRefusal::Unavailable);
    }
    let nanos = u32::try_from(now_ms % 1000).map_err(|_| FeedRefusal::Unavailable)? * 1_000_000;
    Ok(Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        now_ms / 1000,
        nanos,
    )))
}

fn millis(clock: &dyn RuntimeClock) -> Result<u64, FeedRefusal> {
    u64::try_from(clock.utc_now().timestamp_millis()).map_err(|_| FeedRefusal::Unavailable)
}

impl DaemonPeerRegistry {
    pub(crate) fn epoch(&self) -> Uuid {
        self.epoch
    }
    pub(crate) fn organization(&self) -> Uuid {
        Uuid::from_bytes(*self.organization.as_bytes())
    }
    pub(crate) fn machine(&self) -> &MachineId {
        &self.machine
    }
    pub fn new(
        machine: MachineId,
        organization: OrganizationId,
        clock: Arc<dyn RuntimeClock>,
        allocator: Box<dyn DaemonPeerGenerationPort>,
    ) -> Result<Self, FeedRefusal> {
        let epoch = fresh_id(millis(&*clock)?)?;
        let machine_uuid = machine
            .as_str()
            .parse()
            .map_err(|_| FeedRefusal::ScopeMismatch)?;
        Ok(Self {
            machine,
            machine_uuid,
            organization,
            epoch,
            clock,
            allocator: AsyncMutex::new(allocator),
            directory: Mutex::new(Directory {
                active: None,
                events: broadcast::channel(256).0,
            }),
        })
    }

    fn directory(&self) -> MutexGuard<'_, Directory> {
        let mut directory = self
            .directory
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if directory.active.as_ref().is_some_and(|p| {
            self.clock.monotonic_now() >= p.expires
                || millis(&*self.clock).map_or(true, |now| now >= p.entry.not_after_unix_ms)
        }) {
            directory.withdraw();
        }
        directory
    }

    pub(crate) fn subscribe(&self, machine: Uuid) -> Result<DirectorySubscription, FeedRefusal> {
        if machine != self.machine_uuid {
            return Err(FeedRefusal::ScopeMismatch);
        }
        let directory = self.directory();
        let entries = directory.active.iter().map(|p| p.entry.clone()).collect();
        Ok(DirectorySubscription {
            snapshot: Event::Snapshot {
                broker_epoch: self.epoch,
                cursor: 1,
                entries,
            },
            events: directory.events.subscribe(),
            machine,
            epoch: self.epoch,
            cursor: 1,
        })
    }

    pub(crate) fn challenge(
        &self,
        machine: Uuid,
        addr: SocketAddr,
        key: &str,
        opening_deadline: ClockInstant,
    ) -> Result<Challenge, FeedRefusal> {
        if machine != self.machine_uuid || !addr.ip().is_loopback() || addr.port() == 0 {
            return Err(FeedRefusal::ScopeMismatch);
        }
        let key = STANDARD
            .decode(key)
            .map_err(|_| FeedRefusal::Unauthorized)?
            .into_boxed_slice()
            .try_into()
            .map_err(|_| FeedRefusal::Unauthorized)?;
        let mut nonce = [0; 32];
        getrandom::fill(&mut nonce).map_err(|_| FeedRefusal::Unavailable)?;
        let deadline = opening_deadline.min(
            self.clock
                .monotonic_now()
                .after(Duration::from_millis(CHALLENGE_MS)),
        );
        Ok(Challenge {
            nonce,
            key,
            addr,
            deadline,
        })
    }

    pub(crate) async fn register(
        self: &Arc<Self>,
        challenge: Challenge,
        signature: &str,
    ) -> Result<Registration, FeedRefusal> {
        let signature = STANDARD
            .decode(signature)
            .map_err(|_| FeedRefusal::Unauthorized)?;
        let machine = self.machine_uuid;
        let deadline = challenge.deadline;
        if self.clock.monotonic_now() >= deadline {
            return Err(FeedRefusal::Unauthorized);
        }
        let verified = tokio::task::spawn_blocking(move || {
            peer_pop::verify(
                machine,
                challenge.addr,
                &challenge.nonce,
                &challenge.key,
                &signature,
            )
            .then_some(challenge)
        })
        .await
        .map_err(|_| FeedRefusal::Unavailable)?
        .ok_or(FeedRefusal::Unauthorized)?;
        // Serialize reservation through publication so a delayed writer cannot publish
        // an older generation over a newer one. Cancellation can only leave a gap.
        let mut allocator = self.allocator.lock().await;
        if self.clock.monotonic_now() >= deadline {
            return Err(FeedRefusal::Unauthorized);
        }
        let generation = allocator
            .allocate_next_generation(&self.machine, self.clock.utc_now().timestamp_millis())
            .await
            .map_err(|_| FeedRefusal::Unavailable)?;
        let now = self.clock.monotonic_now();
        if now >= deadline || generation == 0 {
            return Err(FeedRefusal::Unavailable);
        }
        let utc = millis(&*self.clock)?;
        let key = fresh_id(utc)?;
        let entry = BrokerPeerRecord {
            machine_id: machine,
            organization_id: Uuid::from_bytes(*self.organization.as_bytes()),
            identity_key_id: key,
            algorithm: Algorithm::MlDsa65,
            serving_generation: generation,
            ml_dsa65_public_key_base64: STANDARD.encode(verified.key.as_slice()),
            udp_addr: verified.addr,
            not_after_unix_ms: utc + LEASE_TTL_MS,
        };
        let reply = RegistrationReply::Registered {
            broker_epoch: self.epoch,
            machine_id: machine,
            organization_id: entry.organization_id,
            identity_key_id: key,
            serving_generation: generation,
            not_after_unix_ms: entry.not_after_unix_ms,
        };
        let replaced = CancellationToken::new();
        let mut directory = self.directory();
        if let Some(old) = &directory.active {
            if old.entry.serving_generation >= generation {
                return Err(FeedRefusal::Unavailable);
            }
            old.replaced.cancel();
        }
        directory.active = Some(ActivePeer {
            entry: entry.clone(),
            expires: now.after(Duration::from_millis(LEASE_TTL_MS)),
            replaced: replaced.clone(),
        });
        let _ = directory.events.send(Change::Identity(entry));
        Ok(Registration {
            registry: Arc::clone(self),
            key,
            reply,
            replaced,
            renew_at: now.after(RENEW_AFTER),
        })
    }
}

/// The serving socket owns the lease, including cancellation during the response write.
pub(crate) struct Registration {
    registry: Arc<DaemonPeerRegistry>,
    key: Uuid,
    pub(crate) reply: RegistrationReply,
    pub(crate) replaced: CancellationToken,
    pub(crate) renew_at: ClockInstant,
}

impl Registration {
    pub(crate) fn renew(&mut self) -> Result<(), FeedRefusal> {
        let mut directory = self.registry.directory();
        let active = directory
            .active
            .as_mut()
            .filter(|p| p.entry.identity_key_id == self.key)
            .ok_or(FeedRefusal::Unavailable)?;
        let clock = &*self.registry.clock;
        let now = clock.monotonic_now();
        let expires = millis(clock)?
            .checked_add(LEASE_TTL_MS)
            .ok_or(FeedRefusal::Unavailable)?;
        if now < self.renew_at || now >= active.expires || expires <= active.entry.not_after_unix_ms
        {
            return Err(FeedRefusal::Unavailable);
        }
        self.renew_at = now.after(RENEW_AFTER);
        active.expires = now.after(Duration::from_millis(LEASE_TTL_MS));
        active.entry.not_after_unix_ms = expires;
        let generation = active.entry.serving_generation;
        let _ = directory.events.send(Change::Renewal {
            generation,
            key: self.key,
            expires,
        });
        Ok(())
    }
}
impl Drop for Registration {
    fn drop(&mut self) {
        let mut directory = self.registry.directory();
        if directory
            .active
            .as_ref()
            .is_some_and(|p| p.entry.identity_key_id == self.key)
        {
            directory.withdraw();
        }
    }
}

#[cfg(test)]
#[path = "daemon_peer_registry_test.rs"]
mod tests;
