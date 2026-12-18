mod binding_stores;

use aws_lc_rs::signature::{KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use central_link_protocol::ticket_authority_feed::{
    AuthorityDelta, AuthorityFloor, RevocationPush, RevocationSyncChunk, RevocationSyncReady,
    TicketAuthorityFeedFrame as Upstream, TicketAuthorityRefusal,
};
use router_clock::ManualClock;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    sync::Arc,
    time::Duration,
};
use switchboard_central_link::ticket_authority_lane::TicketAuthoritySink;
use switchboard_machine_core_store::{DaemonPeerGenerationStore, MACHINE_LOCAL_DATABASE};
use switchboard_router_broker::{
    BrokerRole,
    authority_projection::AuthorityProjectionHub,
    broker_transport::{BrokerServer, BrokerSocketPaths, FixtureUidAuthenticator},
    broker_wire::{
        AuthorityBrokerFrame as Frame, BrokerOpeningRequest as Open, BrokerUpgradeAttemptOutcome,
        MintBearerRequest, MintBearerResponse, MintRefusalReason,
        PeerDirectoryBrokerEvent as Event, RegistrationProof, RegistrationReply, read_control,
        read_feed, read_secret_frame, write_control,
    },
    cdhash_manifest::decode_hex,
    daemon_peer_registry::DaemonPeerRegistry,
    person_mint::{MintFuture, PersonMintPort, PersonMintService},
    session_binding::SessionBindingHub,
};
use switchboard_session_read_service::RevocationGate;
use switchboard_ticket_authority::TicketAuthorityGate;
use tempfile::TempDir;
use tokio::{io::AsyncReadExt, net::UnixStream, task::JoinSet};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use workspace_ids::TicketAuthoritySyncId;

const MACHINE: &str = "019f0000-0000-7000-8000-00000000c001";
const PERSON: &str = "019f0000-0000-7000-8000-00000000c002";
const ORG: &str = "019f0000-0000-7000-8000-00000000c003";
const UPSTREAM: &str = "019f0000-0000-7000-8000-00000000c004";
const LOCAL: &str = "019f0000-0000-7000-8000-00000000c005";

pub(super) fn private_root() -> TempDir {
    let root = tempfile::Builder::new()
        .prefix("b")
        .rand_bytes(5)
        .tempdir()
        .unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    root
}
fn machine() -> Uuid {
    MACHINE.parse().unwrap()
}

struct TestSignIn {
    available: bool,
}
impl PersonMintPort for TestSignIn {
    fn mint_fresh<'a>(
        &'a self,
        target: &'a workspace_ids::MachineId,
        _: router_clock::ClockInstant,
    ) -> MintFuture<'a> {
        Box::pin(async move {
            if !self.available {
                return Err(MintRefusalReason::ProviderUnavailable);
            }
            Ok(central_person_link_client::GatewayUpgrade {
                bearer: zeroize::Zeroizing::new("signed.fixture.bearer".into()),
                url: format!("wss://central.example/v1/organizations/{ORG}/ws/cli"),
                organization_id: ORG.parse().unwrap(),
                person_id: PERSON.parse().unwrap(),
                target_machine_id: target.as_str().parse().unwrap(),
                jti: LOCAL.parse().unwrap(),
            })
        })
    }
}

struct Pair {
    daemon: TempDir,
    gateway: TempDir,
    clock: Arc<ManualClock>,
    gate: TicketAuthorityGate,
    bindings: Arc<SessionBindingHub>,
    shutdown: CancellationToken,
    tasks: JoinSet<std::io::Result<()>>,
}
impl Pair {
    async fn start(database: &Path) -> Self {
        Self::with_mint(database, false).await
    }
    async fn with_mint(database: &Path, available: bool) -> Self {
        let daemon = private_root();
        let gateway = private_root();
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let store = DaemonPeerGenerationStore::open(database).await.unwrap();
        let registry = Arc::new(
            DaemonPeerRegistry::new(
                MACHINE.parse().unwrap(),
                ORG.parse().unwrap(),
                clock.clone(),
                Box::new(store),
            )
            .unwrap(),
        );
        let hub = Arc::new(AuthorityProjectionHub::new(
            MACHINE.parse().unwrap(),
            PERSON.parse().unwrap(),
        ));
        let gate =
            TicketAuthorityGate::new(Arc::new(RevocationGate::new(clock.clone())), clock.clone())
                .with_observer(hub.clone());
        let bindings = Arc::new(SessionBindingHub::new(&registry));
        let shutdown = CancellationToken::new();
        let mut tasks = JoinSet::new();
        // The two test sockets select roles on the server side. Both see the same directory.
        for (dir, role) in [
            (&daemon, BrokerRole::Daemon),
            (&gateway, BrokerRole::Gateway),
        ] {
            let server = BrokerServer::bind_fixture(
                &dir.path().canonicalize().unwrap(),
                FixtureUidAuthenticator(role),
                hub.clone(),
                registry.clone(),
                Arc::new(PersonMintService::new(
                    Some(Arc::new(TestSignIn { available })),
                    ORG.parse().unwrap(),
                    PERSON.parse().unwrap(),
                    clock.clone(),
                )),
                bindings.clone(),
            )
            .unwrap();
            for name in ["mint.sock", "broker.sock"] {
                assert_eq!(
                    fs::metadata(dir.path().join(name))
                        .unwrap()
                        .permissions()
                        .mode()
                        & 0o777,
                    0o600
                );
            }
            tasks.spawn(server.serve(shutdown.clone()));
        }
        Self {
            daemon,
            gateway,
            clock,
            gate,
            bindings,
            shutdown,
            tasks,
        }
    }
    async fn stop(mut self) {
        self.shutdown.cancel();
        while let Some(result) = self.tasks.join_next().await {
            result.unwrap().unwrap();
        }
        for dir in [&self.gateway, &self.daemon] {
            assert!(!dir.path().join("broker.sock").exists());
            assert!(!dir.path().join("mint.sock").exists());
        }
    }
    async fn connect(&self, dir: &TempDir, opening: Open) -> UnixStream {
        let mut socket = UnixStream::connect(dir.path().join("broker.sock"))
            .await
            .unwrap();
        write_control(&mut socket, &opening).await.unwrap();
        socket
    }
    async fn authority(&self, machine_id: Uuid) -> UnixStream {
        self.connect(
            &self.daemon,
            Open::SubscribePersonOnMachineAuthority {
                protocol_version: 1,
                sync_id: LOCAL.parse().unwrap(),
                machine_id,
            },
        )
        .await
    }
    async fn directory(&self) -> UnixStream {
        self.connect(
            &self.gateway,
            Open::SubscribePeerDirectory {
                protocol_version: 1,
                target_machine_id: machine(),
            },
        )
        .await
    }
    async fn register(&self, valid: bool) -> (UnixStream, RegistrationReply) {
        let key = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[17; 32]).unwrap();
        let public = key.public_key().as_ref();
        let mut stream = self
            .connect(
                &self.daemon,
                Open::RegisterDaemonPeerStart {
                    protocol_version: 1,
                    machine_id: machine(),
                    ml_dsa65_public_key_base64: STANDARD.encode(public),
                    loopback_udp_addr: "127.0.0.1:41234".parse().unwrap(),
                },
            )
            .await;
        let RegistrationReply::Challenge {
            nonce_hex,
            expires_after_ms: 5000,
        } = read_control(&mut stream).await.unwrap()
        else {
            panic!()
        };
        let nonce = decode_hex::<32>(&nonce_hex).unwrap();
        let message = [
            b"switchboard-daemon-peer-pop-v1\0".as_slice(),
            machine().as_bytes(),
            b"127.0.0.1:41234\0",
            &nonce,
            public,
        ]
        .concat();
        let mut signature = [0; 3309];
        key.sign(&message, &mut signature).unwrap();
        if !valid {
            signature[0] ^= 1;
        }
        write_control(
            &mut stream,
            &RegistrationProof::RegisterDaemonPeerProof {
                signature_base64: STANDARD.encode(signature),
            },
        )
        .await
        .unwrap();
        let reply = read_control(&mut stream).await.unwrap();
        (stream, reply)
    }
}

#[tokio::test]
async fn daemon_binding_socket_tracks_sqlite_generation_and_withdrawal() {
    use switchboard_router_broker::broker_wire::{
        FeedRefusal, WorkspaceBindingBrokerEvent as Feed,
    };

    let root = private_root();
    let mut pair = Pair::start(&root.path().join(MACHINE_LOCAL_DATABASE)).await;
    let stores = binding_stores::BindingStores::open(root.path(), &pair.clock).await;
    let mut expected = binding_stores::BindingStores::registered_binding();
    let directory = stores.directory.clone();
    let bindings = pair.bindings.clone();
    let stop = pair.shutdown.child_token();
    let shutdown = stop.clone();
    pair.tasks.spawn(async move {
        bindings.run(directory, shutdown).await;
        Ok(())
    });
    pair.bindings.wait_for_fixture_publication().await;
    let opening = |machine_id| Open::SubscribeSessionWorkspaceBindings {
        protocol_version: 1,
        machine_id,
    };
    let mut wrong = pair
        .connect(&pair.daemon, opening(LOCAL.parse().unwrap()))
        .await;
    assert!(matches!(
        read_feed::<Feed>(&mut wrong).await.unwrap(),
        Feed::Refused {
            reason: FeedRefusal::ScopeMismatch,
            ..
        }
    ));
    assert_eq!(wrong.read(&mut [0]).await.unwrap(), 0);

    let mut socket = pair.connect(&pair.daemon, opening(machine())).await;
    let Feed::SnapshotChunk {
        broker_epoch,
        revision,
        chunk_index: 0,
        last: true,
        bindings,
    } = read_feed(&mut socket).await.unwrap()
    else {
        panic!("expected one complete binding snapshot");
    };
    assert_eq!(bindings, [expected.clone()]);

    stores.advance_attachment().await;
    expected.attachment_generation = 2;
    assert_eq!(
        read_feed::<Feed>(&mut socket).await.unwrap(),
        Feed::BindingChanged {
            broker_epoch,
            revision: revision + 1,
            binding: expected.clone()
        }
    );
    stores.withdraw().await;
    expected.workspace_id = None;
    assert_eq!(
        read_feed::<Feed>(&mut socket).await.unwrap(),
        Feed::BindingChanged {
            broker_epoch,
            revision: revision + 2,
            binding: expected
        }
    );

    // Invalidate only the feed. The listener stays up to deliver the refusal.
    stop.cancel();
    assert!(matches!(
        read_feed::<Feed>(&mut socket).await.unwrap(),
        Feed::Refused {
            reason: FeedRefusal::Unavailable,
            ..
        }
    ));
    assert_eq!(socket.read(&mut [0]).await.unwrap(), 0);
    pair.stop().await;
}

#[tokio::test]
async fn reservation_precedes_publication_and_disconnect_withdraws_across_boots() {
    let root = private_root();
    let database = root.path().join(MACHINE_LOCAL_DATABASE);
    let mut epoch = None;
    for generation in 1..=2 {
        let pair = Pair::start(&database).await;
        let mut feed = pair.directory().await;
        let Event::Snapshot {
            broker_epoch,
            cursor: 1,
            entries,
        } = read_feed(&mut feed).await.unwrap()
        else {
            panic!()
        };
        assert!(entries.is_empty());
        assert_ne!(epoch, Some(broker_epoch));
        epoch = Some(broker_epoch);
        let (_, bad) = pair.register(false).await;
        assert!(matches!(
            bad,
            RegistrationReply::Refused {
                reason: switchboard_router_broker::broker_wire::FeedRefusal::Unauthorized,
                ..
            }
        ));
        let (lease, registered) = pair.register(true).await;
        let RegistrationReply::Registered {
            identity_key_id,
            serving_generation,
            broker_epoch: boot,
            not_after_unix_ms,
            ..
        } = registered
        else {
            panic!()
        };
        assert_eq!(
            (boot, serving_generation, not_after_unix_ms),
            (broker_epoch, generation, 300000)
        );
        let Event::PeerIdentityChanged {
            cursor: 2, entry, ..
        } = read_feed(&mut feed).await.unwrap()
        else {
            panic!()
        };
        assert_eq!(
            (entry.identity_key_id, entry.serving_generation),
            (identity_key_id, generation)
        );
        let mut reader = DaemonPeerGenerationStore::open(&database).await.unwrap();
        assert_eq!(
            reader
                .current_generation(&MACHINE.parse().unwrap())
                .await
                .unwrap(),
            Some(generation)
        );
        reader.close().await.unwrap();
        pair.clock.advance(Duration::from_secs(150)).unwrap();
        assert_eq!(
            read_feed::<Event>(&mut feed).await.unwrap(),
            Event::PeerLeaseRenewed {
                broker_epoch,
                cursor: 3,
                machine_id: machine(),
                serving_generation: generation,
                identity_key_id,
                not_after_unix_ms: 450000
            }
        );
        drop(lease);
        assert_eq!(
            read_feed::<Event>(&mut feed).await.unwrap(),
            Event::PeerWithdrawn {
                broker_epoch,
                cursor: 4,
                machine_id: machine()
            }
        );
        pair.stop().await;
    }
}

#[tokio::test]
async fn applied_gate_pushes_are_scoped_and_a_gap_fences_the_socket() {
    let root = private_root();
    let pair = Pair::start(&root.path().join(MACHINE_LOCAL_DATABASE)).await;
    for (id, reason) in [
        (machine(), TicketAuthorityRefusal::Unavailable {}),
        (
            ORG.parse().unwrap(),
            TicketAuthorityRefusal::NotPermitted {},
        ),
    ] {
        let mut stream = pair.authority(id).await;
        let Frame::Refused { frame } = read_feed(&mut stream).await.unwrap() else {
            panic!()
        };
        assert_eq!(frame.reason, reason);
        assert_eq!(stream.read(&mut [0]).await.unwrap(), 0);
    }
    let sync_id: TicketAuthoritySyncId = UPSTREAM.parse().unwrap();
    let person = |id: &str, revision| AuthorityFloor::Person {
        person_id: id.parse().unwrap(),
        revision,
        admits: true,
    };
    pair.gate.begin(sync_id.clone());
    assert!(pair.gate.receive(Upstream::SyncChunk(RevocationSyncChunk {
        sync_id: sync_id.clone(),
        snapshot_seq: 9,
        chunk_index: 0,
        is_last_chunk: true,
        ticket_keys: vec![],
        floors: vec![person(PERSON, 1), person(ORG, 1)]
    })));
    assert!(pair.gate.receive(Upstream::Ready(RevocationSyncReady {
        sync_id: sync_id.clone(),
        last_stream_seq: 0,
        ready_durable_seq: 9
    })));
    let mut stream = pair.authority(machine()).await;
    let Frame::SyncChunk { frame } = read_feed(&mut stream).await.unwrap() else {
        panic!()
    };
    assert_eq!(frame.floors, [person(PERSON, 1)]);
    assert_eq!(frame.sync_id.as_str(), LOCAL);
    assert!(
        matches!(read_feed::<Frame>(&mut stream).await.unwrap(),Frame::Ready{frame} if frame.last_stream_seq==0)
    );
    let change = |id, stream_seq| {
        Upstream::Push(RevocationPush {
            sync_id: sync_id.clone(),
            stream_seq,
            delta: AuthorityDelta::Floor {
                floor: person(id, 2),
            },
        })
    };
    assert!(pair.gate.receive(change(ORG, 1)));
    assert!(pair.gate.receive(change(PERSON, 2)));
    let Frame::Push { frame } = read_feed(&mut stream).await.unwrap() else {
        panic!()
    };
    assert_eq!(frame.stream_seq, 1);
    assert_eq!(
        frame.delta,
        AuthorityDelta::Floor {
            floor: person(PERSON, 2)
        }
    );
    let deltas = [
        AuthorityDelta::Floor {
            floor: AuthorityFloor::Organization {
                revision: 2,
                admits: true,
            },
        },
        AuthorityDelta::TicketKeyRetired {
            kid: LOCAL.parse().unwrap(),
        },
        AuthorityDelta::TicketKeyRevoked {
            kid: UPSTREAM.parse().unwrap(),
        },
    ];
    for (sequence, delta) in (3..).zip(deltas) {
        assert!(pair.gate.receive(Upstream::Push(RevocationPush {
            sync_id: sync_id.clone(),
            stream_seq: sequence,
            delta: delta.clone()
        })));
        let Frame::Push { frame } = read_feed(&mut stream).await.unwrap() else {
            panic!("missing authority delta")
        };
        assert_eq!((frame.stream_seq, frame.delta), (sequence - 1, delta));
    }
    assert!(!pair.gate.receive(change(PERSON, 7)));
    assert!(
        matches!(read_feed::<Frame>(&mut stream).await.unwrap(),Frame::Refused{frame} if frame.reason==TicketAuthorityRefusal::Unavailable{})
    );
    assert_eq!(stream.read(&mut [0]).await.unwrap(), 0);
    pair.stop().await;
}

#[tokio::test]
async fn mint_refuses_without_a_scoped_provider_and_closes_after_one_response() {
    let root = private_root();
    let pair = Pair::start(&root.path().join(MACHINE_LOCAL_DATABASE)).await;
    let mut socket = UnixStream::connect(pair.gateway.path().join("mint.sock"))
        .await
        .unwrap();
    write_control(
        &mut socket,
        &MintBearerRequest::MintPersonUpgradeBearer {
            protocol_version: 1,
            target_machine_id: ORG.parse().unwrap(),
            previous: BrokerUpgradeAttemptOutcome::Initial {},
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        read_secret_frame(&mut socket).await.unwrap(),
        MintBearerResponse::Refused {
            reason: MintRefusalReason::ProviderUnavailable,
            ..
        }
    ));
    assert_eq!(socket.read(&mut [0]).await.unwrap(), 0);
    let mut wrong = pair
        .connect(
            &pair.gateway,
            Open::SubscribePersonOnMachineAuthority {
                protocol_version: 1,
                sync_id: LOCAL.parse().unwrap(),
                machine_id: machine(),
            },
        )
        .await;
    assert!(read_feed::<Frame>(&mut wrong).await.is_err());
    pair.stop().await;
}

#[test]
fn socket_parent_cannot_be_a_symlink_or_accessible_to_other_users() {
    let root = private_root();
    let parent = root.path().canonicalize().unwrap();
    let link = parent.join("alias");
    symlink(&parent, &link).unwrap();
    assert!(BrokerSocketPaths::fixture(&link).is_err());
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o750)).unwrap();
    assert!(BrokerSocketPaths::fixture(&parent).is_err());
}

#[tokio::test]
async fn both_endpoints_drop_idle_openings_on_their_injected_deadline() {
    use router_clock::RuntimeClock;
    let root = private_root();
    let pair = Pair::start(&root.path().join(MACHINE_LOCAL_DATABASE)).await;
    for (name, seconds) in [("mint.sock", 2), ("broker.sock", 5)] {
        let mut socket = UnixStream::connect(pair.gateway.path().join(name))
            .await
            .unwrap();
        let delay = Duration::from_secs(seconds);
        pair.clock
            .not_due_check_now(pair.clock.monotonic_now().after(delay))
            .await;
        pair.clock.advance(delay).unwrap();
        assert_eq!(socket.read(&mut [0]).await.unwrap(), 0);
    }
    pair.stop().await;
}

#[tokio::test]
async fn live_mint_listener_sheds_excess_connections_and_bursts() {
    let root = private_root();
    let pair = Pair::start(&root.path().join(MACHINE_LOCAL_DATABASE)).await;
    let path = pair.gateway.path().join("mint.sock");
    let mut idle = Vec::new();
    for _ in 0..8 {
        idle.push(UnixStream::connect(&path).await.unwrap())
    }
    let mut extra = UnixStream::connect(&path).await.unwrap();
    assert_eq!(extra.read(&mut [0]).await.unwrap(), 0);
    pair.clock.advance(Duration::from_secs(2)).unwrap();
    for mut stream in idle {
        assert_eq!(stream.read(&mut [0]).await.unwrap(), 0)
    }
    pair.clock.advance(Duration::from_secs(5)).unwrap();
    let ask = MintBearerRequest::MintPersonUpgradeBearer {
        protocol_version: 1,
        target_machine_id: machine(),
        previous: BrokerUpgradeAttemptOutcome::Initial {},
    };
    for _ in 0..10 {
        let mut stream = UnixStream::connect(&path).await.unwrap();
        write_control(&mut stream, &ask).await.unwrap();
        assert!(matches!(
            read_secret_frame(&mut stream).await.unwrap(),
            MintBearerResponse::Refused {
                reason: MintRefusalReason::ProviderUnavailable,
                ..
            }
        ));
        assert_eq!(stream.read(&mut [0]).await.unwrap(), 0);
    }
    let mut excess = UnixStream::connect(&path).await.unwrap();
    assert_eq!(excess.read(&mut [0]).await.unwrap(), 0);
    pair.stop().await;
}

#[tokio::test]
async fn gateway_socket_hands_off_one_pinned_bearer_and_rejects_reissued_jti() {
    let root = private_root();
    let pair = Pair::with_mint(&root.path().join(MACHINE_LOCAL_DATABASE), true).await;
    let remote = UPSTREAM.parse().unwrap();
    let request = MintBearerRequest::MintPersonUpgradeBearer {
        protocol_version: 1,
        target_machine_id: remote,
        previous: BrokerUpgradeAttemptOutcome::CentralUnavailable503 {},
    };
    for attempt in 0..2 {
        let mut socket = UnixStream::connect(pair.gateway.path().join("mint.sock"))
            .await
            .unwrap();
        write_control(&mut socket, &request).await.unwrap();
        let reply = read_secret_frame(&mut socket).await.unwrap();
        if attempt == 0 {
            let MintBearerResponse::Minted {
                target_machine_id,
                organization_id,
                person_id,
                bearer,
                ..
            } = reply
            else {
                panic!("mint refused")
            };
            assert_eq!(target_machine_id, remote);
            assert_eq!(organization_id.to_string(), ORG);
            assert_eq!(person_id.to_string(), PERSON);
            assert_eq!(bearer.as_str(), "signed.fixture.bearer");
        } else {
            assert!(matches!(
                reply,
                MintBearerResponse::Refused {
                    reason: MintRefusalReason::AlreadySpent,
                    ..
                }
            ));
        }
        assert_eq!(socket.read(&mut [0]).await.unwrap(), 0);
    }
    pair.stop().await;
}
