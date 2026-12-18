//! The socket determines the authenticated role before any application bytes are read.
#[cfg(any(test, feature = "fixture-broker"))]
pub use crate::peer_authentication::FixtureUidAuthenticator;
use crate::{
    BrokerRole, MAX_BROKER_FEED_FRAME_BYTES,
    authority_projection::{AuthorityProjectionHub, AuthoritySubscription, refusal},
    broker_sockets::BoundSocket,
    broker_stream::BrokerStream,
    broker_wire::{
        AuthorityBrokerFrame, BrokerOpeningRequest as Open, FeedRefusal, MintBearerRequest,
        MintBearerResponse, MintRefusalReason, PeerDirectoryBrokerEvent as Event,
        RegistrationProof, RegistrationReply, WorkspaceBindingBrokerEvent, read_control,
        write_control, write_frame,
    },
    daemon_peer_registry::{DaemonPeerRegistry, DirectorySubscription, Registration},
};
pub use crate::{
    broker_sockets::BrokerSocketPaths,
    peer_authentication::{LocalPeerAuthenticator, MacOsPeerAuthenticator},
};
use router_clock::{ClockInstant, RuntimeClock, timeout_at};
use std::{io, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWrite},
    sync::Semaphore,
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy)]
enum SocketKind {
    Mint,
    Broker,
}

#[derive(Clone, Copy)]
struct Limits {
    connections: usize,
    burst: u64,
    rate: u64,
    deadline: Duration,
}

impl SocketKind {
    fn limits(self) -> Limits {
        match self {
            Self::Mint => Limits {
                connections: 8,
                burst: 10,
                rate: 2,
                deadline: Duration::from_secs(2),
            },
            Self::Broker => Limits {
                connections: 16,
                burst: 16,
                rate: 4,
                deadline: Duration::from_secs(5),
            },
        }
    }
}

struct AcceptRateLimiter {
    clock: Arc<dyn RuntimeClock>,
    limits: Limits,
    last: ClockInstant,
    credit: u128,
}
const UNIT: u128 = 1_000_000_000;
impl AcceptRateLimiter {
    fn new(clock: Arc<dyn RuntimeClock>, limits: Limits) -> Self {
        Self {
            last: clock.monotonic_now(),
            clock,
            limits,
            credit: u128::from(limits.burst) * UNIT,
        }
    }
    fn admit(&mut self) -> bool {
        let now = self.clock.monotonic_now();
        let elapsed = now.saturating_duration_since(self.last).as_nanos();
        self.last = now;
        self.credit = (self.credit + elapsed * u128::from(self.limits.rate))
            .min(u128::from(self.limits.burst) * UNIT);
        if self.credit < UNIT {
            return false;
        }
        self.credit -= UNIT;
        true
    }
}

#[derive(Clone)]
struct Services {
    auth: Arc<dyn LocalPeerAuthenticator>,
    hub: Arc<AuthorityProjectionHub>,
    registry: Arc<DaemonPeerRegistry>,
}

pub struct BrokerServer {
    mint: BoundSocket,
    broker: BoundSocket,
    services: Services,
}

impl BrokerServer {
    pub fn bind(
        paths: &BrokerSocketPaths,
        auth: MacOsPeerAuthenticator,
        hub: Arc<AuthorityProjectionHub>,
        registry: Arc<DaemonPeerRegistry>,
    ) -> io::Result<Self> {
        Self::bind_with(paths, Arc::new(auth), hub, registry)
    }

    #[cfg(any(test, feature = "fixture-broker"))]
    pub fn bind_fixture(
        root: &std::path::Path,
        auth: FixtureUidAuthenticator,
        hub: Arc<AuthorityProjectionHub>,
        registry: Arc<DaemonPeerRegistry>,
    ) -> io::Result<Self> {
        Self::bind_with(
            &BrokerSocketPaths::fixture(root)?,
            Arc::new(auth),
            hub,
            registry,
        )
    }

    fn bind_with(
        paths: &BrokerSocketPaths,
        auth: Arc<dyn LocalPeerAuthenticator>,
        hub: Arc<AuthorityProjectionHub>,
        registry: Arc<DaemonPeerRegistry>,
    ) -> io::Result<Self> {
        if !hub.serves(registry.machine()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            mint: paths.bind("mint.sock")?,
            broker: paths.bind("broker.sock")?,
            services: Services {
                auth,
                hub,
                registry,
            },
        })
    }

    pub async fn serve(self, shutdown: CancellationToken) -> io::Result<()> {
        let stop = shutdown.child_token();
        let (mint, broker) = tokio::join!(
            self.services.accept(&self.mint, SocketKind::Mint, &stop),
            self.services
                .accept(&self.broker, SocketKind::Broker, &stop)
        );
        mint.and(broker)
    }
}

enum Session {
    Closed,
    Authority(AuthoritySubscription),
    Directory(DirectorySubscription),
    Registered(Registration),
}

impl Services {
    async fn accept(
        &self,
        socket: &BoundSocket,
        kind: SocketKind,
        stop: &CancellationToken,
    ) -> io::Result<()> {
        let limits = kind.limits();
        let slots = Arc::new(Semaphore::new(limits.connections));
        let mut bucket = AcceptRateLimiter::new(self.registry.clock.clone(), limits);
        let mut tasks = JoinSet::new();
        let outcome = loop {
            let accepted = tokio::select! {
                biased;
                () = stop.cancelled() => break Ok(()),
                finished = tasks.join_next(), if !tasks.is_empty() => {
                    if let Some(Err(error)) = finished {break Err(io::Error::other(error));}
                    continue;
                }
                result = socket.listener.accept() => result,
            };
            let (stream, _) = match accepted {
                Ok(pair) => pair,
                Err(e) => break Err(e),
            };
            let Ok(slot) = slots.clone().try_acquire_owned() else {
                continue;
            };
            if !bucket.admit() {
                continue;
            }
            let services = self.clone();
            let deadline = bucket.last.after(limits.deadline);
            tasks.spawn(async move {
                // Keep the slot until SecCode finishes even if the request times out.
                let auth = services.auth.clone();
                let opening = async {
                    let (role, mut socket, permit) = tokio::task::spawn_blocking(move || {
                        let role = auth.authenticate(&stream)?;
                        Ok::<_, io::Error>((role, BrokerStream(stream), slot))
                    })
                    .await
                    .map_err(io::Error::other)??;
                    if services.registry.clock.monotonic_now() >= deadline {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    let session = match kind {
                        SocketKind::Mint => mint(&mut socket, role).await?,
                        SocketKind::Broker => services.open(&mut socket, role, deadline).await?,
                    };
                    Ok::<_, io::Error>((session, socket, permit))
                };
                if let Ok(Ok((session, socket, _slot))) =
                    timeout_at(&*services.registry.clock, deadline, opening).await
                {
                    let _ = drive(socket, session, &*services.registry.clock).await;
                }
            });
        };
        stop.cancel();
        tasks.shutdown().await;
        outcome
    }

    async fn open(
        &self,
        socket: &mut BrokerStream,
        role: BrokerRole,
        deadline: ClockInstant,
    ) -> io::Result<Session> {
        match (role, read_control::<Open>(socket).await?) {
            (
                BrokerRole::Daemon,
                Open::SubscribePersonOnMachineAuthority {
                    protocol_version: 1,
                    sync_id,
                    machine_id,
                },
            ) => match self.hub.subscribe(machine_id, sync_id.clone()) {
                Ok(feed) => return Ok(Session::Authority(feed)),
                Err(reason) => send(socket, &refusal(sync_id, reason)).await?,
            },
            (
                BrokerRole::Gateway,
                Open::SubscribePeerDirectory {
                    protocol_version: 1,
                    target_machine_id,
                },
            ) => match self.registry.subscribe(target_machine_id) {
                Ok(feed) => return Ok(Session::Directory(feed)),
                Err(reason) => send(socket, &directory_refusal(reason)).await?,
            },
            (
                BrokerRole::Daemon,
                Open::RegisterDaemonPeerStart {
                    protocol_version: 1,
                    machine_id,
                    loopback_udp_addr,
                    ml_dsa65_public_key_base64,
                },
            ) => {
                let result = match self.registry.challenge(
                    machine_id,
                    loopback_udp_addr,
                    &ml_dsa65_public_key_base64,
                    deadline,
                ) {
                    Err(reason) => Err(reason),
                    Ok(challenge) => {
                        write_control(socket, &challenge.reply()).await?;
                        let RegistrationProof::RegisterDaemonPeerProof { signature_base64 } =
                            read_control(socket).await?;
                        self.registry.register(challenge, &signature_base64).await
                    }
                };
                match result {
                    Ok(lease) => {
                        write_control(socket, &lease.reply).await?;
                        return Ok(Session::Registered(lease));
                    }
                    Err(reason) => {
                        write_control(
                            socket,
                            &RegistrationReply::Refused {
                                reason,
                                detail: "registration refused".into(),
                            },
                        )
                        .await?
                    }
                }
            }
            (
                BrokerRole::Daemon,
                Open::SubscribeSessionWorkspaceBindings {
                    protocol_version: 1,
                    machine_id,
                },
            ) => {
                let reason = if machine_id.to_string() == self.registry.machine().as_str() {
                    FeedRefusal::Unavailable
                } else {
                    FeedRefusal::ScopeMismatch
                };
                send(
                    socket,
                    &WorkspaceBindingBrokerEvent::Refused {
                        reason,
                        detail: "bindings unavailable".into(),
                    },
                )
                .await?;
            }
            _ => return Err(io::ErrorKind::PermissionDenied.into()),
        }
        Ok(Session::Closed)
    }
}

// The scoped credential provider and authoritative bindings are PR 2 components.
// Until then neither endpoint may issue authority.
async fn mint(socket: &mut BrokerStream, role: BrokerRole) -> io::Result<Session> {
    if role != BrokerRole::Gateway {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let MintBearerRequest::MintPersonUpgradeBearer {
        protocol_version: 1,
        target_machine_id,
        ..
    } = read_control(socket).await?
    else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    let reason = if target_machine_id.get_version_num() == 7
        && target_machine_id.get_variant() == uuid::Variant::RFC4122
    {
        MintRefusalReason::ProviderUnavailable
    } else {
        MintRefusalReason::TargetMismatch
    };
    write_control(
        socket,
        &MintBearerResponse::Refused {
            reason,
            retry_after_ms: None,
            detail: "credential unavailable".into(),
        },
    )
    .await?;
    Ok(Session::Closed)
}

fn directory_refusal(reason: FeedRefusal) -> Event {
    Event::Refused {
        reason,
        detail: "directory unavailable".into(),
    }
}

async fn send(
    out: &mut (impl AsyncWrite + Unpin),
    frame: &impl serde::Serialize,
) -> io::Result<()> {
    write_frame(out, frame, MAX_BROKER_FEED_FRAME_BYTES).await
}

async fn drive(
    mut socket: BrokerStream,
    session: Session,
    clock: &dyn RuntimeClock,
) -> io::Result<()> {
    if let Session::Registered(mut lease) = session {
        loop {
            tokio::select! {
                biased;
                _ = socket.read_u8() => return Ok(()),
                () = lease.replaced.cancelled() => return Ok(()),
                () = clock.sleep_until(lease.renew_at) => lease.renew().map_err(|_|io::ErrorKind::TimedOut)?,
            }
        }
    }
    let (mut reader, mut writer) = tokio::io::split(socket);
    let feed = async {
        match session {
            Session::Authority(mut stream) => loop {
                let frame = stream.next().await;
                if matches!(frame, AuthorityBrokerFrame::Refused { .. })
                    || stream.fence.is_cancelled()
                {
                    return send(&mut writer, &stream.unavailable()).await;
                }
                tokio::select! {
                    biased;
                    // Cancelling a partial write must close the socket without appending another frame.
                    () = stream.fence.cancelled() => return Ok(()),
                    result = send(&mut writer,&frame) => result?,
                }
            },
            Session::Directory(mut stream) => {
                send(&mut writer, &stream.snapshot).await?;
                loop {
                    match stream.next().await {
                        Ok(event) => send(&mut writer, &event).await?,
                        Err(reason) => return send(&mut writer, &directory_refusal(reason)).await,
                    }
                }
            }
            Session::Closed | Session::Registered(_) => Ok(()),
        }
    };
    tokio::select! {
        _ = reader.read_u8() => Ok(()),
        result = feed => result,
    }
}

#[cfg(test)]
#[path = "broker_transport_test.rs"]
mod tests;
