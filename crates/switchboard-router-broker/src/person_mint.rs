//! A gateway may choose a narrower machine pin. Central owns the actual grants.
use crate::{
    MAX_BROKER_CONTROL_FRAME_BYTES,
    broker_transport::AcceptRateLimiter,
    broker_wire::{
        BrokerUpgradeAttemptOutcome as Previous, MintBearerResponse as Response,
        MintRefusalReason as Reason,
    },
};
use central_person_link_client::{
    FleetCredentialError, GatewayUpgrade, PersonLinkClient, PersonLinkError,
};
use router_clock::{ClockInstant, RuntimeClock};
use std::{
    collections::VecDeque,
    future::Future,
    io,
    pin::Pin,
    sync::{Arc, Mutex},
};
use tokio::io::{AsyncWrite, AsyncWriteExt};
use uuid::Uuid;
use workspace_ids::MachineId;
use zeroize::Zeroizing;

pub type MintFuture<'a> = Pin<Box<dyn Future<Output = Result<GatewayUpgrade, Reason>> + Send + 'a>>;
pub trait PersonMintPort: Send + Sync {
    fn mint_fresh<'a>(&'a self, machine: &'a MachineId, deadline: ClockInstant) -> MintFuture<'a>;
}
impl PersonMintPort for PersonLinkClient {
    fn mint_fresh<'a>(&'a self, machine: &'a MachineId, deadline: ClockInstant) -> MintFuture<'a> {
        Box::pin(async move {
            self.mint_tui_gateway_upgrade(machine, deadline)
                .await
                .map_err(|error| match error {
                    PersonLinkError::Credential(
                        FleetCredentialError::Missing
                        | FleetCredentialError::SignInAgain(_)
                        | FleetCredentialError::InvalidStoredCredential,
                    ) => Reason::LoginRequired,
                    PersonLinkError::MintRefused(status) if status.as_u16() == 401 => {
                        Reason::LoginRequired
                    }
                    _ => Reason::ProviderUnavailable,
                })
        })
    }
}

struct MintState {
    gateway: AcceptRateLimiter,
    aggregate: AcceptRateLimiter,
    spent: VecDeque<Uuid>,
}
pub struct PersonMintService {
    provider: Option<Arc<dyn PersonMintPort>>,
    organization: Uuid,
    person: Uuid,
    state: Mutex<MintState>,
}

fn refused(reason: Reason, retry_after_ms: Option<u64>) -> Response {
    Response::Refused {
        reason,
        retry_after_ms,
        detail: "credential unavailable".into(),
    }
}
fn v7(id: Uuid) -> bool {
    id.get_version_num() == 7 && id.get_variant() == uuid::Variant::RFC4122
}

impl PersonMintService {
    pub async fn for_enrollment(
        root: &std::path::Path,
        organization: Uuid,
        person: Uuid,
        deployment: String,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        #[cfg(target_os = "macos")]
        let provider = {
            let root = root.to_owned();
            let client_clock = clock.clone();
            tokio::task::spawn_blocking(move || {
                use central_person_link_client::{FleetTarget, LoginKeychainCredential};
                let path = root.join("central-target.json");
                let path = if path.is_file() {
                    path
                } else {
                    root.join("prod-central-target.json")
                };
                let target = FleetTarget::read(&path).ok()?;
                if !target.matches_enrollment(&organization.to_string(), &deployment) {
                    return None;
                }
                let home = switchboard_local_peer_auth::current_user_home().ok()?;
                let store = Arc::new(LoginKeychainCredential::for_target(&target, &home));
                Some(
                    Arc::new(PersonLinkClient::new(target, store, client_clock).ok()?)
                        as Arc<dyn PersonMintPort>,
                )
            })
            .await
            .ok()
            .flatten()
        };
        #[cfg(not(target_os = "macos"))]
        let provider = {
            let _ = (root, deployment);
            None
        };
        Self::new(provider, organization, person, clock)
    }

    pub fn new(
        provider: Option<Arc<dyn PersonMintPort>>,
        organization: Uuid,
        person: Uuid,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            provider,
            organization,
            person,
            state: Mutex::new(MintState {
                gateway: AcceptRateLimiter::mint_bucket(clock.clone()),
                aggregate: AcceptRateLimiter::mint_bucket(clock),
                spent: VecDeque::new(),
            }),
        }
    }
    fn charge(&self) -> Result<(), Response> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| refused(Reason::ProviderUnavailable, None))?;
        if !state.gateway.admit() {
            return Err(refused(
                Reason::RateLimited,
                Some(state.gateway.retry_after_ms()),
            ));
        }
        if !state.aggregate.admit() {
            return Err(refused(
                Reason::RateLimited,
                Some(state.aggregate.retry_after_ms()),
            ));
        }
        Ok(())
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
        self.charge()?;
        let provider = self
            .provider
            .as_ref()
            .ok_or_else(|| refused(Reason::LoginRequired, None))?;
        // No reported outcome proves a pre-send failure. Even a 503 can follow a claim.
        let grant = match previous {
            Previous::Initial {}
            | Previous::TransportOrTimeout {}
            | Previous::CentralUnavailable503 {}
            | Previous::LinkLost {}
            | Previous::UpgradeRefused { .. } => provider
                .mint_fresh(&target, deadline)
                .await
                .map_err(|reason| refused(reason, None))?,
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
