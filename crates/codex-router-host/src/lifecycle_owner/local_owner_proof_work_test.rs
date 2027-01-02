//! `mac-cutover/V10` case 8 at the Host's operator dispatch (`pq-cryptography/R10`, V8;
//! `initiative/D135`): the owner's `IssueLocalOwnerProof` issues a proof for the person this
//! Mac's enrollment names; a child-only `RestartRouter` rotates the key, so the earlier proof
//! is refused and a fresh one is accepted; a single flipped bit in the prefix, payload or tag
//! is refused; and an enrollment that names no owner, or no enrollment at all, issues
//! nothing. Every request goes through the Host's own `handle_operator_work`, on one
//! injected clock; the whole-process run has only the system clock (Lead decision G13).

use router_clock::ClockNow as _;
use std::path::PathBuf;
use std::sync::Arc;

use router_clock::{ManualClock, RuntimeClock};
use switchboard_credentials_store::{
    CREDENTIALS_DATABASE, CredentialsStore, EnrollmentRowChange, EnrollmentRowWrite,
    StoredEnrollmentRow,
};
use switchboard_ticket_authority::{
    IssuedLocalOwnerProof, LocalOwnerProofAuthority, LocalOwnerProofRefusal,
};
use workspace_ids::{MachineId, PersonId};

use super::super::request_admission::{OperatorRuntimeContext, OperatorWork, handle_operator_work};
use super::super::{
    ChildCommandSpec, HostConfig, ManagedChildLaunchPlans, ManagedUpdateInputs, RouterCondition,
    RuntimeState,
};
use crate::{OperatorFrame, OperatorRequest, TerminalClassification};

const OWNER: &str = "019a0000-0000-7000-8000-0000000000b7";
const EPOCH: &str = "2030-03-17T17:46:40Z";

/// The Host's operator dispatch over one router root, with its own proof key and clock.
struct OperatorDispatch {
    root: tempfile::TempDir,
    config: HostConfig,
    plans: ManagedChildLaunchPlans,
    updates: ManagedUpdateInputs,
    state: RuntimeState,
    executable: PathBuf,
    proofs: LocalOwnerProofAuthority,
    clock: Arc<ManualClock>,
}

impl OperatorDispatch {
    async fn new() -> Self {
        let root = tempfile::tempdir().expect("router root");
        let executable = std::env::current_exe().expect("current exe");
        #[cfg(target_os = "macos")]
        let own_program_policy = {
            let pin = switchboard_local_peer_auth::PinnedTestProgram::current_process(
                switchboard_local_peer_auth::OwnProgram::Router,
            )
            .expect("signed test binary");
            switchboard_local_peer_auth::OwnProgramPolicy::pinned_test(vec![pin])
        };
        #[cfg(not(target_os = "macos"))]
        let own_program_policy = switchboard_local_peer_auth::OwnProgramPolicy::for_current_build();
        let config = HostConfig::new(crate::HostConfigInputs {
            coordination_paths: crate::HostCoordinationPaths::for_router_root(root.path()),
            router_endpoint: "127.0.0.1:9".parse().expect("router address"),
            mcp_bind: "127.0.0.1:0".parse().expect("MCP address"),
            app_server_socket: root.path().join("app.sock"),
            managed_executable: executable.clone(),
            deadlines: crate::HostDeadlines::production(),
        })
        .with_own_program_policy(own_program_policy);
        let identity = codex_native_integration::executable_identity(&executable)
            .await
            .expect("executable identity");
        let plans = ManagedChildLaunchPlans::new(
            Some(ChildCommandSpec::new(executable.clone())),
            crate::AppServerLaunchPlan::new(
                ChildCommandSpec::new(executable.clone()),
                identity,
                "test".to_owned(),
            ),
        );
        Self {
            root,
            config,
            plans,
            updates: ManagedUpdateInputs::production(),
            state: RuntimeState::ready(
                RouterCondition::OwnedReachable,
                crate::AppServerReadiness::Ready {
                    running_version: "test".to_owned(),
                    remote_control_server_name: None,
                },
            ),
            executable,
            proofs: LocalOwnerProofAuthority::new(rustix::process::geteuid().as_raw())
                .expect("proof key"),
            clock: Arc::new(ManualClock::new(EPOCH.parse().expect("epoch"))),
        }
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.clock.utc_now().timestamp_millis()).expect("after 1970")
    }

    /// Enrolls this Mac in `credentials.sqlite`, its enrollment naming `owner` when given;
    /// answers the machine id.
    async fn enroll(&self, owner: Option<&str>) -> MachineId {
        let mut store = CredentialsStore::open(&self.root.path().join(CREDENTIALS_DATABASE))
            .await
            .expect("credentials store");
        let now_ms = self.clock.utc_now().timestamp_millis();
        let machine_id = store
            .load_or_create_machine_id(now_ms)
            .await
            .expect("machine identity");
        let mut sealed = vec![1];
        sealed.resize(30, 0);
        let row = StoredEnrollmentRow::Active {
            generation: 1,
            organization_id: "019a0000-0000-7000-8000-000000000001".into(),
            deployment: "https://signin.example/".into(),
            enrollment_id: "019a0000-0000-7000-8000-000000000002".into(),
            owner_person_id: owner.map(|owner| owner.parse().expect("person")),
            sealed,
        };
        assert_eq!(
            store
                .write_enrollment_row(&machine_id, 0, now_ms, |_| {
                    EnrollmentRowChange::<()>::Write(row)
                })
                .await
                .expect("enrollment write"),
            EnrollmentRowWrite::Applied
        );
        store.close().await.expect("close credentials store");
        machine_id
    }

    /// Dispatches `request` as the Host does and answers every frame it sent.
    async fn dispatch(&mut self, request: OperatorRequest) -> Vec<OperatorFrame> {
        let (sender, mut receiver) = tokio::sync::mpsc::channel(16);
        let (_ack, reexecuting_ack) = tokio::sync::oneshot::channel();
        let mut app_server = None;
        let mut router_child = None;
        let mut active_app_server_restart = None;
        let mut active_router_restart = None;
        let mut active_update = None;
        let mut active_host_replacement = None;
        let mut active_status = None;
        let mut connection_tasks = tokio::task::JoinSet::new();
        handle_operator_work(
            OperatorWork {
                peer: None,
                verified_program: None,
                request,
                response: sender,
                reexecuting_ack,
            },
            OperatorRuntimeContext {
                host_clock: self.clock.clone(),
                rex_binding: None,
                state: &mut self.state,
                app_server: &mut app_server,
                router_child: &mut router_child,
                config: &self.config,
                mcp_listen_address: None,
                child_launch_plans: &self.plans,
                update_inputs: &self.updates,
                last_good_router_executable: Some(self.executable.clone()),
                active_router_restore_active: false,
                active_app_server_restart: &mut active_app_server_restart,
                active_router_restart: &mut active_router_restart,
                active_update: &mut active_update,
                active_host_replacement: &mut active_host_replacement,
                active_status: &mut active_status,
                update_drain_active: false,
                router_executable_observer: Arc::new(tokio::sync::Mutex::new(
                    crate::RouterExecutableObserver::capture(
                        Ok(self.executable.clone()),
                        "test".to_owned(),
                    ),
                )),
                local_owner_proofs: &self.proofs,
                interactive_admission: None,
                connection_tasks: &mut connection_tasks,
            },
        )
        .await;
        while let Some(finished) = connection_tasks.join_next().await {
            finished.expect("operator connection task");
        }
        // An admitted Router restart keeps its teardown here, unpolled: only the rotation
        // it makes before teardown is under test.
        drop(active_router_restart);
        let mut frames = Vec::new();
        while let Ok(frame) = receiver.try_recv() {
            frames.push(frame);
        }
        frames
    }

    /// Issues a proof directly through the proof helper (exercising generation, rotation,
    /// and enrollment validation while `host.sock` refuses `IssueLocalOwnerProof`).
    async fn issue(&mut self) -> crate::HostTerminalResponse {
        let (sender, mut receiver) = tokio::sync::mpsc::channel(4);
        super::issue_local_owner_proof(
            self.proofs.issuer(),
            self.config
                .coordination_paths()
                .router_root()
                .map(|root| root.join(CREDENTIALS_DATABASE)),
            Arc::clone(&self.clock) as Arc<dyn RuntimeClock>,
            self.state.snapshot(),
            sender,
        )
        .await;
        let frame = receiver.try_recv().expect("one terminal answer");
        let OperatorFrame::Terminal(answer) = frame else {
            panic!("one terminal answer: {frame:?}");
        };
        answer
    }

    async fn dispatch_as(
        &mut self,
        request: OperatorRequest,
        verified_program: Option<switchboard_local_peer_auth::OwnProgram>,
    ) -> Vec<OperatorFrame> {
        let (sender, mut receiver) = tokio::sync::mpsc::channel(16);
        let (_ack, reexecuting_ack) = tokio::sync::oneshot::channel();
        let mut app_server = None;
        let mut router_child = None;
        let mut active_app_server_restart = None;
        let mut active_router_restart = None;
        let mut active_update = None;
        let mut active_host_replacement = None;
        let mut active_status = None;
        let mut connection_tasks = tokio::task::JoinSet::new();
        handle_operator_work(
            OperatorWork {
                peer: None,
                verified_program,
                request,
                response: sender,
                reexecuting_ack,
            },
            OperatorRuntimeContext {
                host_clock: self.clock.clone(),
                rex_binding: None,
                state: &mut self.state,
                app_server: &mut app_server,
                router_child: &mut router_child,
                config: &self.config,
                mcp_listen_address: None,
                child_launch_plans: &self.plans,
                update_inputs: &self.updates,
                last_good_router_executable: Some(self.executable.clone()),
                active_router_restore_active: false,
                active_app_server_restart: &mut active_app_server_restart,
                active_router_restart: &mut active_router_restart,
                active_update: &mut active_update,
                active_host_replacement: &mut active_host_replacement,
                active_status: &mut active_status,
                update_drain_active: false,
                router_executable_observer: Arc::new(tokio::sync::Mutex::new(
                    crate::RouterExecutableObserver::capture(
                        Ok(self.executable.clone()),
                        "test".to_owned(),
                    ),
                )),
                local_owner_proofs: &self.proofs,
                interactive_admission: None,
                connection_tasks: &mut connection_tasks,
            },
        )
        .await;
        while let Some(finished) = connection_tasks.join_next().await {
            finished.expect("operator connection task");
        }
        drop(active_router_restart);
        let mut frames = Vec::new();
        while let Ok(frame) = receiver.try_recv() {
            frames.push(frame);
        }
        frames
    }
}

fn issued(answer: &crate::HostTerminalResponse) -> IssuedLocalOwnerProof {
    assert_eq!(
        answer.classification(),
        TerminalClassification::Succeeded,
        "{}",
        answer.message()
    );
    answer.local_owner_proof().expect("a proof").clone()
}

/// `token` with one bit flipped at byte `index`, when the result is still text.
fn flipped(token: &str, index: usize, bit: u8) -> Option<String> {
    let mut bytes = token.as_bytes().to_vec();
    *bytes.get_mut(index)? ^= 1 << bit;
    String::from_utf8(bytes).ok()
}

#[tokio::test]
async fn a_router_restart_refuses_the_earlier_proof_and_a_fresh_one_is_accepted() {
    let mut host = OperatorDispatch::new().await;
    let machine = host.enroll(Some(OWNER)).await;
    let owner: PersonId = OWNER.parse().expect("person");
    let verifier = host.proofs.verifier();

    let before = issued(&host.issue().await);
    assert_eq!(before.expires_at_ms, host.now_ms() + 60_000);
    let accepted = verifier
        .verify(&before.token, &machine, host.now_ms())
        .expect("a fresh proof is accepted");
    assert_eq!(accepted.enrolled_owner_person_id, owner);

    let restart = host.dispatch(OperatorRequest::RestartRouter).await;
    assert!(
        matches!(
            restart.as_slice(),
            [OperatorFrame::Progress(
                crate::HostProgress::PreparingRouter
            )]
        ),
        "the child-only restart is admitted: {restart:?}"
    );
    assert_eq!(
        verifier.verify(&before.token, &machine, host.now_ms()),
        Err(LocalOwnerProofRefusal::TagMismatch),
        "a proof issued before the restart is refused after it"
    );

    let after = issued(&host.issue().await);
    assert_ne!(after.token, before.token);
    let accepted = verifier
        .verify(&after.token, &machine, host.now_ms())
        .expect("a proof issued after the restart is accepted");
    assert_eq!(accepted.enrolled_owner_person_id, owner);

    // One flipped bit in the `lop1.` prefix, the payload or the tag is refused.
    let tag_start = after.token.rfind('.').expect("tag segment") + 1;
    for (part, index) in [("prefix", 0), ("payload", 10), ("tag", tag_start + 3)] {
        for bit in 0..8 {
            if let Some(tampered) = flipped(&after.token, index, bit) {
                assert!(
                    verifier.verify(&tampered, &machine, host.now_ms()).is_err(),
                    "{part} bit {bit} flipped is refused"
                );
            }
        }
    }
}

#[tokio::test]
async fn no_proof_is_issued_without_an_enrollment_that_names_its_owner() {
    let mut not_enrolled = OperatorDispatch::new().await;
    let answer = not_enrolled.issue().await;
    assert_eq!(answer.classification(), TerminalClassification::Unavailable);
    assert!(answer.local_owner_proof().is_none());
    assert!(
        answer.message().contains("not enrolled"),
        "{}",
        answer.message()
    );

    let mut unnamed = OperatorDispatch::new().await;
    unnamed.enroll(None).await;
    let answer = unnamed.issue().await;
    assert_eq!(answer.classification(), TerminalClassification::Unavailable);
    assert!(answer.local_owner_proof().is_none());
    assert!(
        answer.message().contains("does not name its owner"),
        "{}",
        answer.message()
    );
}

#[tokio::test]
async fn host_sock_refuses_issue_local_owner_proof_to_every_program() {
    use switchboard_local_peer_auth::OwnProgram;
    let mut host = OperatorDispatch::new().await;
    host.enroll(Some(OWNER)).await;

    let callers = [
        None,
        Some(OwnProgram::Router),
        Some(OwnProgram::Collaboration),
        Some(OwnProgram::Sessions),
        Some(OwnProgram::Gateway),
        Some(OwnProgram::Daemon),
    ];
    for caller in callers {
        let frames = host
            .dispatch_as(OperatorRequest::IssueLocalOwnerProof, caller)
            .await;
        let [OperatorFrame::Terminal(answer)] = frames.as_slice() else {
            panic!("expected one terminal refusal for {caller:?}: {frames:?}");
        };
        assert_eq!(answer.classification(), TerminalClassification::Failed);
        assert!(answer.local_owner_proof().is_none());
        assert_eq!(answer.message(), "this proof is not given out at present");
    }
}
