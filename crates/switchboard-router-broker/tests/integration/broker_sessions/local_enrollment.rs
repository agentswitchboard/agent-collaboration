//! What a local peer is told of this Mac's enrollment, and who is told nothing.
use super::{
    LOCAL, MACHINE, MACHINE_LOCAL_DATABASE, ORG, Open, PERSON, Pair, private_root, read_control,
    write_control,
};
use std::sync::Arc;
use switchboard_machine_core_store::DaemonPeerGenerationStore;
use switchboard_router_broker::{
    BrokerRole,
    authority_projection::AuthorityProjectionHub,
    broker_transport::{BrokerServer, FixtureUidAuthenticator},
    broker_wire::LocalEnrollmentReply,
    daemon_peer_registry::DaemonPeerRegistry,
    local_enrollment::LocalEnrollmentInfo,
    person_mint::PersonMintService,
    session_binding::SessionBindingHub,
};
use tempfile::TempDir;
use tokio::{io::AsyncReadExt, net::UnixStream, task::JoinHandle};
use tokio_util::sync::CancellationToken;

const DESCRIBE: Open = Open::DescribeLocalEnrollment {
    protocol_version: 1,
};

pub(super) fn enrolled_mac() -> LocalEnrollmentInfo {
    LocalEnrollmentInfo {
        machine_id: MACHINE.parse().unwrap(),
        organization_id: ORG.parse().unwrap(),
        person_id: PERSON.parse().unwrap(),
        service_id: LOCAL.parse().unwrap(),
        endpoint_ids: ["claude-local", "codex-local"].map(str::to_owned).to_vec(),
        person_link_url: Some(format!(
            "wss://central.example/v1/organizations/{ORG}/ws/cli"
        )),
    }
}

/// What the peer on the other end sent before it ended the connection cleanly.
async fn bytes_until_eof(mut socket: UnixStream) -> Vec<u8> {
    let mut sent = Vec::new();
    socket.read_to_end(&mut sent).await.unwrap();
    sent
}

/// What a peer that refused sent before the connection was gone, cleanly or not.
async fn bytes_until_closed(mut socket: UnixStream) -> Vec<u8> {
    let mut sent = Vec::new();
    // A peer that closed with our request unread may reset the connection.
    let _reset = socket.read_to_end(&mut sent).await;
    sent
}

/// Wrong behavior rejected: a gateway or daemon is told another identity, more than one frame,
/// is left holding an open connection, or has it reset instead of ended.
#[tokio::test]
async fn a_gateway_and_a_daemon_are_each_told_exactly_this_macs_enrollment_once() {
    let root = private_root();
    let pair = Pair::with_mint(&root.path().join(MACHINE_LOCAL_DATABASE), true).await;
    for dir in [&pair.gateway, &pair.daemon] {
        let mut socket = pair.connect(dir, DESCRIBE).await;
        let reply: LocalEnrollmentReply = read_control(&mut socket).await.unwrap();
        assert_eq!(
            reply,
            LocalEnrollmentReply::Described {
                machine_id: MACHINE.parse().unwrap(),
                organization_id: ORG.parse().unwrap(),
                person_id: PERSON.parse().unwrap(),
                service_id: LOCAL.parse().unwrap(),
                endpoint_ids: vec!["claude-local".to_owned(), "codex-local".to_owned()],
                person_link_url: Some(format!(
                    "wss://central.example/v1/organizations/{ORG}/ws/cli"
                )),
            }
        );
        assert!(bytes_until_eof(socket).await.is_empty());
    }
    pair.stop().await;
}

/// Wrong behavior rejected: the mint socket describes the enrollment, or a protocol version
/// this Router does not speak is answered as if it were version 1.
#[tokio::test]
async fn the_mint_socket_and_other_protocol_versions_are_told_nothing() {
    let root = private_root();
    let pair = Pair::with_mint(&root.path().join(MACHINE_LOCAL_DATABASE), true).await;
    let mut mint = UnixStream::connect(pair.gateway.path().join("mint.sock"))
        .await
        .unwrap();
    write_control(&mut mint, &DESCRIBE).await.unwrap();
    assert!(bytes_until_closed(mint).await.is_empty());
    for protocol_version in [0, 2] {
        let socket = pair
            .connect(
                &pair.gateway,
                Open::DescribeLocalEnrollment { protocol_version },
            )
            .await;
        assert!(
            bytes_until_closed(socket).await.is_empty(),
            "version {protocol_version}"
        );
    }
    pair.stop().await;
}

/// Wrong behavior rejected: a Mac without a Central target is described with a `null` or made-up
/// Person link, or with any field, credential or byte beyond its enrollment.
#[tokio::test]
async fn a_mac_without_a_central_target_is_described_without_a_person_link() {
    // Arrange
    let served = ServedBroker::start(
        BrokerRole::Gateway,
        LocalEnrollmentInfo {
            person_link_url: None,
            ..enrolled_mac()
        },
    )
    .await;

    // Act
    let told = bytes_until_eof(served.asked_to_describe().await).await;

    // Assert: exactly one length-prefixed frame, then the end of the connection.
    let described = format!(
        r#"{{"kind":"described","machineId":"{MACHINE}","organizationId":"{ORG}","personId":"{PERSON}","serviceId":"{LOCAL}","endpointIds":["claude-local","codex-local"]}}"#
    );
    let length = u32::try_from(described.len()).unwrap().to_be_bytes();
    assert_eq!(told, [length.as_slice(), described.as_bytes()].concat());
    served.stop().await;
}

/// Wrong behavior rejected: any authenticated local peer is told the enrollment, whatever its
/// role.
#[tokio::test]
async fn a_peer_that_is_neither_gateway_nor_daemon_is_told_nothing() {
    let served = ServedBroker::start(BrokerRole::RouterBroker, enrolled_mac()).await;
    let told = bytes_until_closed(served.asked_to_describe().await).await;
    assert!(told.is_empty());
    served.stop().await;
}

/// One broker whose every local peer is authenticated as one role.
struct ServedBroker {
    /// Holds the machine-local database.
    _root: TempDir,
    sockets: TempDir,
    shutdown: CancellationToken,
    serving: JoinHandle<std::io::Result<()>>,
}

impl ServedBroker {
    async fn start(role: BrokerRole, enrollment: LocalEnrollmentInfo) -> Self {
        let root = private_root();
        let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let store = DaemonPeerGenerationStore::open(&root.path().join(MACHINE_LOCAL_DATABASE))
            .await
            .unwrap();
        let registry = Arc::new(
            DaemonPeerRegistry::new(
                MACHINE.parse().unwrap(),
                ORG.parse().unwrap(),
                clock.clone(),
                Box::new(store),
            )
            .unwrap(),
        );
        let sockets = private_root();
        let bindings = Arc::new(SessionBindingHub::new(&registry));
        let server = BrokerServer::bind_fixture(
            &sockets.path().canonicalize().unwrap(),
            FixtureUidAuthenticator(role),
            Arc::new(AuthorityProjectionHub::new(
                MACHINE.parse().unwrap(),
                PERSON.parse().unwrap(),
            )),
            registry,
            Arc::new(PersonMintService::new(
                None,
                ORG.parse().unwrap(),
                PERSON.parse().unwrap(),
                clock,
            )),
            bindings,
            enrollment,
        )
        .unwrap();
        let shutdown = CancellationToken::new();
        let serving = tokio::spawn(server.serve(shutdown.clone()));
        Self {
            _root: root,
            sockets,
            shutdown,
            serving,
        }
    }

    /// A peer's connection on which it has asked for the enrollment and read nothing yet.
    async fn asked_to_describe(&self) -> UnixStream {
        let mut socket = UnixStream::connect(self.sockets.path().join("broker.sock"))
            .await
            .unwrap();
        write_control(&mut socket, &DESCRIBE).await.unwrap();
        socket
    }

    async fn stop(self) {
        self.shutdown.cancel();
        self.serving.await.unwrap().unwrap();
    }
}
