//! V10 case 8 over the whole Host (`mac-cutover/V10`, `pq-cryptography/V8`, Reviewer A2): the
//! owner's OS user asks the running Host for a local owner proof over its real `host.sock`
//! (peer UID checked), and the proof alone reads a local-only session on `/mcp/session`. A
//! completed child-only `RestartRouter` replaces the Router child while the Host, its listener
//! and its session stay; the proof issued before it is then refused like a tampered one, and a
//! proof issued after it reads again. A Host whose enrollment names no owner issues none.
//!
//! `HostRuntime::run` keeps its own system clock (Lead decision A2): proofs are issued and checked
//! on that clock within one bounded exchange, and nothing waits on it.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use codex_router_host::{
    ChildCommandSpec, ChildOutput, HostConfig, HostConfigInputs, HostCoordinationPaths,
    HostDeadlineInputs, HostDeadlines, HostError, HostExit, HostProgress, HostRuntime,
    HostTerminalResponse, ManagedChildLaunchPlans, ManagedUpdateInputs, OperatorFrame,
    OperatorRequest, TerminalClassification,
};
use collaboration_central_conformance::signin_fixtures::OWNER;
use collaboration_protocol::ProviderIdentity;
use router_clock::ManualClock;
use switchboard_message_system::test_support::EPOCH;
use switchboard_session_calls::{InspectRequest, ReadContractVersion};
use tokio::task::JoinHandle;
use workspace_ids::{AttachmentGeneration, MachineId, PersonId, SessionReadAddress};

use super::read_client::{DirectReader, ReadAnswer};
use super::refused;
use super::seeded_session::seed_registered_session;
use super::stack::{
    central_with_ticket_key, enroll_mac, loopback_link, message_system_fixture, private_directory,
};
use crate::operator_client::send_operator_request;

/// How long one operator exchange, or the Host's start, may take before the case fails.
const BOUND: Duration = Duration::from_secs(20);

/// The local-only session the owner reads: registered with no workspace.
const LOCAL_SESSION: &str = "v10-local-session";

/// A proof token's length (`pq-cryptography/R10`): `lop1.`, the payload, `.`, the tag.
const PROOF_TOKEN_CHARS: usize = 184;

/// The Router child's address and the file it appends its process id to, for the re-executed
/// child case.
const ROUTER_ADDRESS_ENV: &str = "V10_HOST_SOCKET_ROUTER_ADDRESS";
const ROUTER_LOG_ENV: &str = "V10_HOST_SOCKET_ROUTER_LOG";

/// The whole Host over an enrolled Mac's root, with one local-only session saved.
struct SocketHost {
    host: JoinHandle<Result<HostExit, HostError>>,
    paths: HostCoordinationPaths,
    reader: DirectReader,
    machine: MachineId,
    router_log: PathBuf,
    /// The one clock this case's own waits are bounded by: the system clock the Host runs on.
    wait_clock: router_clock::SystemRuntimeClock,
    _central: collaboration_central_tokio::test_support::MachineLinkFixture,
    _root: tempfile::TempDir,
}

/// This module's re-executed child case, named from `module_path!` below the test target.
fn child_selector(case_name: &str) -> String {
    let module = module_path!();
    let relative = module.split_once("::").map_or(module, |(_, path)| path);
    format!("{relative}::{case_name}")
}

/// A loopback port reserved and released, for a listener the Host or its child binds.
fn reserved_port() -> SocketAddr {
    std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|reservation| reservation.local_addr())
        .expect("loopback port")
}

impl SocketHost {
    /// Enrolls a Mac with a real Central, naming `owner` when the grant named one, saves the
    /// local-only session, and runs the Host with a Host-owned Router child until it is ready.
    async fn start(owner: Option<PersonId>) -> Self {
        let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("epoch")));
        let central = central_with_ticket_key(clock.clone()).await;
        let root = tempfile::Builder::new()
            .prefix("v10h-")
            .tempdir_in("/tmp")
            .expect("short root for sockets");
        std::fs::set_permissions(
            root.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .expect("private root");
        let (enrolled, machine) = enroll_mac(&central, root.path(), clock.clone(), owner).await;
        let router_root = enrolled.root().to_owned();
        let collaboration = private_directory(&router_root.join("c"));
        let service_id =
            collaboration_runtime::load_service_identity(&collaboration).expect("service id");
        let owner_human = message_board::HumanId::try_from(OWNER.to_owned()).expect("owner");
        seed_registered_session(
            &collaboration,
            &service_id,
            LOCAL_SESSION,
            None,
            ProviderIdentity::Human {
                human_id: owner_human.clone(),
            },
            clock.clone(),
        )
        .await
        .expect("local-only session");

        let router_address = reserved_port();
        let router_log = router_root.join("router-pids.log");
        std::fs::write(&router_log, b"").expect("router process log");
        let router_command = ChildCommandSpec::new(std::env::current_exe().expect("test binary"))
            .with_arguments([
                "--exact",
                &child_selector("router_child_entrypoint"),
                "--nocapture",
            ])
            .with_environment(ROUTER_ADDRESS_ENV, router_address.to_string())
            .with_environment(ROUTER_LOG_ENV, &router_log)
            .with_output(ChildOutput::Null);
        let native_socket = router_root.join("n.sock");
        let (native_executable, native_plan) =
            crate::runtime_status_retirement::native_launch(&router_root, &native_socket)
                .await
                .expect("native app-server launch");
        let mcp_bind = reserved_port();
        let paths = HostCoordinationPaths::for_router_root(&router_root);
        let config = HostConfig::new(HostConfigInputs {
            coordination_paths: paths.clone(),
            router_endpoint: router_address,
            mcp_bind,
            app_server_socket: native_socket,
            managed_executable: native_executable,
            deadlines: HostDeadlines::new(HostDeadlineInputs {
                router_start: BOUND,
                app_server_start: BOUND,
                remote_control: Duration::from_secs(2),
                endpoint_inspection: Duration::from_secs(1),
                operator_request: BOUND,
            })
            .expect("deadlines"),
        })
        .with_collaboration_directory(collaboration, router_root.join("codex"))
        .with_collaboration_peer_registry_directory(router_root.join("peers"))
        .with_owner_human_id(owner_human)
        // A Host always serves its configured providers; the read service needs their store.
        .with_external_provider_startup(
            codex_router_host::ExternalProviderStartup::unavailable(
                collaboration_protocol::ProviderKind::Cursor,
                "fixture provider is not installed".to_owned(),
                "none needed: the case reads a saved session".to_owned(),
            )
            .expect("unavailable provider"),
        )
        .with_message_system_fixture(message_system_fixture(
            Arc::new(enrolled),
            loopback_link(&central),
            clock,
        ));
        let host = tokio::spawn(HostRuntime::run(
            config,
            ManagedChildLaunchPlans::new(Some(router_command), native_plan),
            ManagedUpdateInputs::production(),
        ));
        let started = Self {
            host,
            paths,
            reader: DirectReader::loopback(format!("http://{mcp_bind}/mcp/session")),
            machine,
            router_log,
            wait_clock: router_clock::SystemRuntimeClock::new(),
            _central: central,
            _root: root,
        };
        let startup = started.operator(OperatorRequest::AwaitHostStart).await;
        assert_eq!(
            terminal(&startup).classification(),
            TerminalClassification::Ready,
            "{startup:?}"
        );
        started
    }

    /// One operator request over the Host's real `host.sock`, answered with every frame.
    async fn operator(&self, request: OperatorRequest) -> Vec<OperatorFrame> {
        send_operator_request(self.paths.operator_socket(), request, BOUND)
            .await
            .expect("host.sock exchange")
    }

    /// The Host's answer to `IssueLocalOwnerProof`.
    async fn issue_proof(&self) -> HostTerminalResponse {
        terminal(&self.operator(OperatorRequest::IssueLocalOwnerProof).await).clone()
    }

    /// Inspects the local-only session presenting `proof` alone.
    async fn inspect_as_owner(&self, proof: &str) -> ReadAnswer {
        let request = InspectRequest {
            address: SessionReadAddress {
                machine_id: self.machine.clone(),
                session_id: LOCAL_SESSION.parse().expect("session id"),
                attachment_generation: AttachmentGeneration::INITIAL,
            },
            read_version: ReadContractVersion::SERVED,
        };
        self.reader
            .call(
                "session_read_inspect",
                &serde_json::to_value(request).expect("inspect request"),
                Some(&format!("LocalOwner {proof}")),
            )
            .await
            .expect("inspect exchange")
    }

    /// The Router child process ids in start order, once `count` have started.
    async fn router_process_ids(&self, count: usize) -> Vec<u32> {
        router_clock::timeout(&self.wait_clock, BOUND, async {
            loop {
                let ids: Vec<u32> = std::fs::read_to_string(&self.router_log)
                    .unwrap_or_default()
                    .lines()
                    .filter_map(|line| line.parse().ok())
                    .collect();
                if ids.len() >= count {
                    return ids;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the Router child started")
    }

    /// Stops the Host the way its signal handler does, so it stops its children.
    async fn stop(self) {
        // Nextest isolates this process, whose Host owns the children and sockets.
        rustix::process::kill_process(rustix::process::getpid(), rustix::process::Signal::TERM)
            .expect("signal the Host");
        router_clock::timeout(&self.wait_clock, BOUND, self.host)
            .await
            .expect("the Host stopped")
            .expect("the Host task joined")
            .expect("the Host stopped cleanly");
    }
}

/// The one terminal frame of an operator exchange.
fn terminal(frames: &[OperatorFrame]) -> &HostTerminalResponse {
    let mut terminals = frames.iter().filter_map(|frame| match frame {
        OperatorFrame::Terminal(answer) => Some(answer),
        OperatorFrame::Progress(_) => None,
    });
    let answer = terminals.next().expect("a terminal frame");
    assert!(terminals.next().is_none(), "exactly one terminal frame");
    answer
}

/// `token` with one bit of one character flipped, the character staying alphanumeric.
fn with_one_bit_flipped(token: &str) -> String {
    let mut bytes = token.as_bytes().to_vec();
    let index = (0..bytes.len())
        .rev()
        .find(|&index| {
            bytes[index].is_ascii_alphanumeric() && (bytes[index] ^ 1).is_ascii_alphanumeric()
        })
        .expect("a character with an alphanumeric neighbour");
    bytes[index] ^= 1;
    String::from_utf8(bytes).expect("ascii token")
}

/// Whether process `process_id` is gone (reaped by the Host that owned it).
fn process_is_gone(process_id: u32) -> bool {
    let process_id = rustix::process::Pid::from_raw(i32::try_from(process_id).expect("pid"))
        .expect("nonzero pid");
    matches!(
        rustix::process::test_kill_process(process_id),
        Err(rustix::io::Errno::SRCH)
    )
}

#[tokio::test]
async fn a_host_sock_proof_reads_until_a_completed_router_restart_and_a_fresh_one_reads_after() {
    let host = SocketHost::start(Some(OWNER.parse().expect("owner"))).await;

    // Arrange: a proof from the running Host, over host.sock.
    let issued = host.issue_proof().await;
    assert_eq!(issued.classification(), TerminalClassification::Succeeded);
    let before = issued
        .local_owner_proof()
        .expect("the proof crosses host.sock")
        .token
        .clone();
    assert!(before.starts_with("lop1."));
    assert_eq!(before.len(), PROOF_TOKEN_CHARS);

    // The proof alone reads the local-only session; one flipped bit is the one refusal.
    let read_before = host.inspect_as_owner(&before).await;
    let inspected = read_before.structured();
    assert_eq!(inspected["kind"], "ok", "{inspected}");
    assert_eq!(inspected["body"]["readiness"]["kind"], "savedNotLoaded");
    assert_eq!(inspected["body"]["readiness"]["savedHead"], "1");
    let tampered = host.inspect_as_owner(&with_one_bit_flipped(&before)).await;
    assert_eq!(tampered.structured(), refused());

    // Act: a child-only Router restart, to completion.
    let first_router = host.router_process_ids(1).await[0];
    let restart = host.operator(OperatorRequest::RestartRouter).await;

    // Assert: a new Router child replaced the old one, and the Host stayed.
    assert_eq!(
        terminal(&restart).classification(),
        TerminalClassification::Succeeded,
        "{restart:?}"
    );
    for phase in [HostProgress::StoppingRouter, HostProgress::RouterReady] {
        assert!(
            restart.iter().any(
                |frame| matches!(frame, OperatorFrame::Progress(progress) if *progress == phase)
            ),
            "the restart streamed {phase:?}: {restart:?}"
        );
    }
    let routers = host.router_process_ids(2).await;
    assert_ne!(routers[1], first_router, "a new Router child runs");
    assert!(
        process_is_gone(first_router),
        "the old Router child is gone"
    );
    assert!(!host.host.is_finished(), "the Host itself kept running");

    // The proof issued before the restart is refused like a tampered one; a fresh proof from
    // the same Host reads the same session exactly as before.
    let stale = host.inspect_as_owner(&before).await;
    assert_eq!(
        (stale.status, stale.body.as_str()),
        (tampered.status, tampered.body.as_str())
    );
    let reissued = host.issue_proof().await;
    assert_eq!(reissued.classification(), TerminalClassification::Succeeded);
    let after = reissued
        .local_owner_proof()
        .expect("a fresh proof")
        .token
        .clone();
    assert_ne!(after, before);
    let read_after = host.inspect_as_owner(&after).await;
    assert_eq!(
        (read_after.status, read_after.body.as_str()),
        (read_before.status, read_before.body.as_str())
    );
    host.stop().await;
}

#[tokio::test]
async fn a_host_whose_enrollment_names_no_owner_issues_no_proof_over_host_sock() {
    let host = SocketHost::start(None).await;

    let issued = host.issue_proof().await;

    assert_eq!(issued.classification(), TerminalClassification::Unavailable);
    assert!(issued.local_owner_proof().is_none());
    host.stop().await;
}

/// The Router child the Host owns and restarts: a health endpoint that logs its process id.
#[tokio::test]
async fn router_child_entrypoint() -> Result<(), Box<dyn std::error::Error>> {
    let Some(address) = std::env::var_os(ROUTER_ADDRESS_ENV) else {
        return Ok(());
    };
    let log = std::env::var_os(ROUTER_LOG_ENV).ok_or("the Router child's process log")?;
    codex_router_test_support::router_health::run_persistent_router_health_fixture(
        address.to_string_lossy().parse()?,
        Path::new(&log),
    )
    .await
}
