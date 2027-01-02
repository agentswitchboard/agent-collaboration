//! A gateway may choose a narrower machine pin. Central owns the actual grants.
use crate::{
    MAX_BROKER_CONTROL_FRAME_BYTES,
    broker_wire::{
        BrokerUpgradeAttemptOutcome as Previous, MintBearerResponse as Response,
        MintRefusalReason as Reason,
    },
    rate_limiter::{AcceptRateLimiter, Limits},
};
use central_person_link_client::{
    FleetCredentialError, FleetTarget, GatewayUpgrade, MintErrorCode, PersonLinkClient,
    PersonLinkError, TokenExchangeError,
};
use router_clock::{ClockInstant, RuntimeClock};
use std::{
    collections::{BTreeMap, VecDeque},
    future::Future,
    io,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::io::{AsyncWrite, AsyncWriteExt};
use uuid::Uuid;
use workspace_ids::MachineId;
use zeroize::Zeroizing;

pub type MintFuture<'a> = Pin<Box<dyn Future<Output = Result<GatewayUpgrade, Reason>> + Send + 'a>>;
pub type DrainFuture<'a> = Pin<Box<dyn Future<Output = bool> + Send + 'a>>;
pub trait PersonMintPort: Send + Sync {
    fn mint_fresh<'a>(&'a self, machine: &'a MachineId, deadline: ClockInstant) -> MintFuture<'a>;

    /// Stops new work and waits for what a finished mint may have left running. `false` when
    /// something still runs at `deadline`.
    fn drain<'a>(&'a self, _deadline: ClockInstant) -> DrainFuture<'a> {
        Box::pin(async { true })
    }
}
impl PersonMintPort for PersonLinkClient {
    fn mint_fresh<'a>(&'a self, machine: &'a MachineId, deadline: ClockInstant) -> MintFuture<'a> {
        Box::pin(async move {
            self.mint_tui_gateway_upgrade(machine, deadline)
                .await
                .map_err(mint_refusal)
        })
    }

    fn drain<'a>(&'a self, deadline: ClockInstant) -> DrainFuture<'a> {
        Box::pin(self.drain_refreshes(deadline))
    }
}

fn mint_refusal(error: PersonLinkError) -> Reason {
    let reason = refusal_reason(&error);
    tracing::warn!(
        step = "broker_mint",
        failure_kind = error.failure_kind(),
        http_status = error.http_status(),
        broker_reason = reason.log_name(),
        "a person mint was refused"
    );
    reason
}

/// `LoginRequired` only when nothing but a new `codex-router central login` helps: it makes
/// the gateway stop and ask the owner.
fn refusal_reason(error: &PersonLinkError) -> Reason {
    match error {
        PersonLinkError::Credential(
            FleetCredentialError::Missing
            | FleetCredentialError::GrantRefused
            | FleetCredentialError::SignInAgain(_)
            | FleetCredentialError::InvalidStoredCredential,
        ) => Reason::LoginRequired,
        PersonLinkError::MintRefused {
            status,
            error: Some(MintErrorCode::SessionRequired),
        } if status.as_u16() == 401 => Reason::LoginRequired,
        PersonLinkError::MintRefused { status, .. }
        | PersonLinkError::Credential(FleetCredentialError::Exchange(
            TokenExchangeError::Refused { status, .. },
        )) if status.as_u16() == 429 => Reason::RateLimited,
        _ => Reason::ProviderUnavailable,
    }
}

const MAX_TRACKED_MINT_TARGETS: usize = 64;
const UPSTREAM_COOLDOWN_MS: u64 = 10_000;

struct MintState {
    per_target: BTreeMap<Uuid, AcceptRateLimiter>,
    upstream_cooldown_until: Option<ClockInstant>,
    aggregate: AcceptRateLimiter,
    spent: VecDeque<Uuid>,
}
pub struct PersonMintService {
    provider: Option<Arc<dyn PersonMintPort>>,
    person_link_url: Option<String>,
    organization: Uuid,
    person: Uuid,
    clock: Arc<dyn RuntimeClock>,
    state: Mutex<MintState>,
}

fn refused(reason: Reason, retry_after_ms: Option<u64>) -> Response {
    Response::Refused {
        reason,
        retry_after_ms,
        detail: "credential unavailable".into(),
    }
}

/// Setting up the person client failed when the broker started: its Central target, credential
/// store or HTTP client could not be used. Signing in repairs none of these.
fn provider_missing() -> Response {
    let reason = Reason::ProviderUnavailable;
    tracing::warn!(
        step = "broker_mint",
        failure_kind = "provider_setup_failed",
        broker_reason = reason.log_name(),
        "a person mint was refused"
    );
    refused(reason, None)
}

fn v7(id: Uuid) -> bool {
    id.get_version_num() == 7 && id.get_variant() == uuid::Variant::RFC4122
}

/// The Central target saved under `root`, when it is this enrollment's. Reads no credential, so
/// it answers before the owner has signed in.
fn enrolled_target(
    root: &std::path::Path,
    organization: Uuid,
    deployment: &str,
) -> Option<FleetTarget> {
    let path = root.join("central-target.json");
    let path = if path.is_file() {
        path
    } else {
        root.join("prod-central-target.json")
    };
    FleetTarget::read(&path)
        .ok()
        .filter(|target| target.matches_enrollment(&organization.to_string(), deployment))
}

impl PersonMintService {
    pub fn for_enrollment(
        root: &std::path::Path,
        organization: Uuid,
        person: Uuid,
        deployment: String,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        let target = enrolled_target(root, organization, &deployment);
        let person_link_url = target
            .as_ref()
            .and_then(FleetTarget::person_link_url)
            .map(String::from);
        #[cfg(target_os = "macos")]
        let provider = {
            use central_person_link_client::LoginKeychainCredential;
            target.and_then(|target| {
                #[cfg(debug_assertions)]
                use central_person_link_client::FleetCredentialStore;
                #[cfg(all(target_os = "macos", debug_assertions))]
                let store: Arc<dyn FleetCredentialStore> = {
                    use crate::debug_file_credential::{
                        DebugCredentialLookup, DebugFileFleetCredentialStore,
                    };
                    match DebugFileFleetCredentialStore::try_for_isolated_root(root) {
                        DebugCredentialLookup::Ready(store) => Arc::new(store),
                        DebugCredentialLookup::Rejected => return None,
                        DebugCredentialLookup::Absent => {
                            let home = switchboard_local_peer_auth::current_user_home().ok()?;
                            Arc::new(LoginKeychainCredential::for_target(&target, &home))
                        }
                    }
                };
                #[cfg(all(target_os = "macos", not(debug_assertions)))]
                let store = {
                    let home = switchboard_local_peer_auth::current_user_home().ok()?;
                    Arc::new(LoginKeychainCredential::for_target(&target, &home))
                };
                let client = PersonLinkClient::new(target, store, clock.clone()).ok()?;
                Some(Arc::new(client) as Arc<dyn PersonMintPort>)
            })
        };
        #[cfg(not(target_os = "macos"))]
        let provider = None;
        Self {
            person_link_url,
            ..Self::new(provider, organization, person, clock)
        }
    }

    /// Where the owner's Person link opens at Central, when this enrollment has a Central
    /// target.
    #[must_use]
    pub fn person_link_url(&self) -> Option<&str> {
        self.person_link_url.as_deref()
    }

    pub fn new(
        provider: Option<Arc<dyn PersonMintPort>>,
        organization: Uuid,
        person: Uuid,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            provider,
            person_link_url: None,
            organization,
            person,
            clock: clock.clone(),
            state: Mutex::new(MintState {
                per_target: BTreeMap::new(),
                upstream_cooldown_until: None,
                aggregate: AcceptRateLimiter::new(clock, Limits::MINT_AGGREGATE),
                spent: VecDeque::new(),
            }),
        }
    }
    fn charge(&self, machine: Uuid) -> Result<(), Response> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| refused(Reason::ProviderUnavailable, None))?;
        let now = self.clock.monotonic_now();
        let limited = |ms| refused(Reason::RateLimited, Some(ms));
        if let Some(until) = state.upstream_cooldown_until
            && now < until
        {
            let remaining = until.saturating_duration_since(now);
            return Err(limited(
                u64::try_from(remaining.as_nanos().div_ceil(1_000_000)).unwrap_or(u64::MAX),
            ));
        }
        // A new target has a full bucket. Do not allocate or evict until both
        // checks succeed under the same lock.
        if let Some(bucket) = state.per_target.get_mut(&machine) {
            bucket.can_admit().map_err(limited)?;
        }
        state.aggregate.can_admit().map_err(limited)?;
        if state.per_target.len() >= MAX_TRACKED_MINT_TARGETS
            && !state.per_target.contains_key(&machine)
            && let Some((&oldest, _)) = state
                .per_target
                .iter()
                .min_by_key(|(_, bucket)| bucket.last_activity())
        {
            state.per_target.remove(&oldest);
        }
        state
            .per_target
            .entry(machine)
            .or_insert_with(|| AcceptRateLimiter::new(self.clock.clone(), Limits::MINT_PER_TARGET))
            .commit_debit();
        state.aggregate.commit_debit();
        Ok(())
    }

    fn upstream_refusal(&self, reason: Reason) -> Response {
        if reason != Reason::RateLimited {
            return refused(reason, None);
        }
        let Ok(mut state) = self.state.lock() else {
            return refused(Reason::ProviderUnavailable, None);
        };
        state.upstream_cooldown_until = Some(
            self.clock
                .monotonic_now()
                .after(Duration::from_millis(UPSTREAM_COOLDOWN_MS)),
        );
        refused(reason, Some(UPSTREAM_COOLDOWN_MS))
    }

    async fn prepare(
        &self,
        machine: Uuid,
        previous: Previous,
        deadline: ClockInstant,
    ) -> Result<GatewayUpgrade, Response> {
        let target: MachineId = machine
            .to_string()
            .parse()
            .map_err(|_| refused(Reason::TargetMismatch, None))?;
        self.charge(machine)?;
        let provider = self.provider.as_ref().ok_or_else(provider_missing)?;
        // No reported outcome proves a pre-send failure. Even a 503 can follow a claim.
        let grant = match previous {
            Previous::Initial {}
            | Previous::TransportOrTimeout {}
            | Previous::CentralUnavailable503 {}
            | Previous::LinkLost {}
            | Previous::UpgradeRefused { .. } => provider
                .mint_fresh(&target, deadline)
                .await
                .map_err(|reason| self.upstream_refusal(reason))?,
        };
        if grant.target_machine_id != machine
            || grant.organization_id != self.organization
            || grant.person_id != self.person
        {
            return Err(refused(Reason::TargetMismatch, None));
        }
        if !v7(grant.jti)
            || !v7(grant.organization_id)
            || !v7(grant.person_id)
            || !(1..=16_384).contains(&grant.bearer.len())
            || !grant
                .bearer
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err(refused(Reason::ProviderUnavailable, None));
        }
        Ok(grant)
    }

    /// Call this once no connection can ask for a mint any more: a refresh keeps running after
    /// its caller left, and must save what Sign-in issued before the process ends. `false` when
    /// one still runs at `deadline`.
    pub async fn drain(&self, deadline: ClockInstant) -> bool {
        match &self.provider {
            Some(provider) => provider.drain(deadline).await,
            None => true,
        }
    }

    pub(crate) async fn deliver(
        &self,
        socket: &mut (impl AsyncWrite + Unpin),
        machine: Uuid,
        previous: Previous,
        deadline: ClockInstant,
    ) -> io::Result<()> {
        let grant = match self.prepare(machine, previous, deadline).await {
            Ok(value) => value,
            Err(response) => return crate::broker_wire::write_control(socket, &response).await,
        };
        let mut packet = Zeroizing::new(Vec::with_capacity(MAX_BROKER_CONTROL_FRAME_BYTES + 4));
        packet.extend_from_slice(&[0; 4]);
        serde_json::to_writer(
            &mut *packet,
            &Response::Minted {
                url: grant.url,
                organization_id: grant.organization_id,
                person_id: grant.person_id,
                target_machine_id: grant.target_machine_id,
                bearer: grant.bearer,
            },
        )?;
        let len = u32::try_from(packet.len() - 4).map_err(|_| io::ErrorKind::InvalidData)?;
        if packet.len() > MAX_BROKER_CONTROL_FRAME_BYTES + 4 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        packet
            .get_mut(..4)
            .ok_or(io::ErrorKind::InvalidData)?
            .copy_from_slice(&len.to_be_bytes());
        // Commit synchronously before the first write. A partial delivery is never retried.
        let fresh = {
            let mut state = self.state.lock().map_err(|_| io::ErrorKind::Other)?;
            if state.spent.contains(&grant.jti) {
                false
            } else {
                if state.spent.len() >= 4096 {
                    state.spent.pop_front();
                }
                state.spent.push_back(grant.jti);
                true
            }
        };
        if fresh {
            socket.write_all(&packet).await
        } else {
            drop(packet);
            crate::broker_wire::write_control(socket, &refused(Reason::AlreadySpent, None)).await
        }
    }
}
#[cfg(test)]
#[path = "person_mint_test.rs"]
mod tests;
