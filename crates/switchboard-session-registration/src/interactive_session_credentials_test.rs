use fleet_identity_protocol::HarnessKind;
use switchboard_credentials_store::StoredCredentialHarness;

use super::{InteractiveHarness, UnknownInteractiveHarness};

#[test]
fn each_admissible_harness_names_its_endpoint_central_program_and_stored_tag() {
    let expected = [
        (
            "antigravity",
            "antigravity-local",
            HarnessKind::Antigravity,
            StoredCredentialHarness::Antigravity,
        ),
        (
            "claude",
            "claude-local",
            HarnessKind::Claude,
            StoredCredentialHarness::Claude,
        ),
        (
            "codex",
            "codex-local",
            HarnessKind::Codex,
            StoredCredentialHarness::Codex,
        ),
        (
            "cursor",
            "cursor-local",
            HarnessKind::Cursor,
            StoredCredentialHarness::Cursor,
        ),
    ];
    for (spelling, endpoint_id, program, stored) in expected {
        let harness = InteractiveHarness::parse(spelling).unwrap();

        assert_eq!(harness.as_str(), spelling);
        assert_eq!(harness.endpoint_id(), endpoint_id);
        assert_eq!(harness.harness_kind(), program);
        assert_eq!(harness.stored(), stored);
        assert_eq!(InteractiveHarness::from_stored(stored), Some(harness));
    }
}

#[test]
fn other_harness_names_are_refused() {
    assert_eq!(
        InteractiveHarness::from_stored(StoredCredentialHarness::parse("custom").unwrap()),
        None
    );
    for unknown in ["custom", "", "Claude", "claude-local", "gemini", "codex "] {
        assert_eq!(
            InteractiveHarness::parse(unknown),
            Err(UnknownInteractiveHarness(unknown.to_owned()))
        );
    }
}

use super::{
    InteractiveAdmissionFailure, InteractiveAdmissionRequest, InteractiveAdmissionStep,
    InteractiveSessionCredentials,
};
use central_link_client::{ClientAction, LinkClient};
use central_link_protocol::{
    CentralCall, CentralCallReply,
    person_link_rpc::{
        JoinRequestResolution, JoinRequestState, SessionActionApprovalRecord,
        SessionApprovalSubject,
    },
    session_action_approval_rpc::{SessionActionApprovalOp, SessionActionApprovalReply},
};
use codex_router_secret_store::data_key_custody::{
    KeychainAccess, KeychainAccessError, KeychainDataKeyCustody,
};
use fleet_identity_protocol::{RegisterFleetSessionReply, SessionCreator, SessionSecret};
use fleet_rpc::Envelope;
use std::sync::Arc;
use switchboard_central_link::central_call_lane::CentralCallHandle;
use switchboard_message_system::{CentralWorkPort, EnrollmentPair, WorkLinkEnrollment};

const MACHINE: &str = "019f0000-0000-7000-8000-00000000b002";
const ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000b001";
const ENROLLMENT: &str = "019f0000-0000-7000-8000-00000000b003";
const WORKSPACE: &str = "019f0000-0000-7000-8000-00000000b004";
const APPROVAL: &str = "019f0000-0000-7000-8000-00000000b005";
const OTHER: &str = "019f0000-0000-7000-8000-00000000b006";

#[tokio::test]
async fn interactive_admission_requires_active_matching_machine_program_and_endpoint() {
    use router_clock::{ManualClock, RuntimeClock};
    use switchboard_credentials_store::{
        CredentialsStore, EnrollmentRowChange, EnrollmentRowWrite, SessionCredentialWrite,
        StoredEnrollmentRow,
    };
    use workspace_ids::SessionRef;

    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::new("2030-03-17T17:46:40Z".parse().unwrap()));
    let now = clock.utc_now().timestamp_millis();
    let mut store = CredentialsStore::open_in_directory_with_clock(root.path(), clock.as_ref())
        .await
        .unwrap();
    let machine_id = store.load_or_create_machine_id(now).await.unwrap();
    let pair = EnrollmentPair::new(
        ORGANIZATION.parse().unwrap(),
        "https://central.example/".parse().unwrap(),
    )
    .unwrap();
    let calls = CentralWorkPort::for_registered_test_lane(
        CentralCallHandle::default(),
        pair,
        machine_id.clone(),
    );
    let address = |name: &str| SessionRef {
        machine_id: machine_id.clone(),
        session_id: name.parse().unwrap(),
    };
    let applied = store
        .write_enrollment_row(&machine_id, 0, now, |_| {
            EnrollmentRowChange::<()>::Write(StoredEnrollmentRow::Active {
                generation: 1,
                organization_id: ORGANIZATION.into(),
                deployment: "https://central.example/".into(),
                enrollment_id: ENROLLMENT.into(),
                owner_person_id: None,
                sealed: vec![1; 30],
            })
        })
        .await
        .unwrap();
    assert_eq!(applied, EnrollmentRowWrite::Applied);
    let store = Arc::new(tokio::sync::Mutex::new(store));
    let sessions = InteractiveSessionCredentials::new(
        calls,
        KeychainDataKeyCustody::with_keychain(root.path().join("secrets"), Arc::new(FixtureKey)),
        store.clone(),
        None,
        clock,
    );
    let codex = InteractiveHarness::Codex;
    assert!(
        !sessions
            .is_admitted_interactive_session(&address("absent"), codex)
            .await
            .unwrap()
    );
    for (index, (name, program, endpoint, enrollment)) in [
        (
            "valid",
            StoredCredentialHarness::Codex,
            "codex-local",
            ENROLLMENT,
        ),
        (
            "wrong-program",
            StoredCredentialHarness::Claude,
            "codex-local",
            ENROLLMENT,
        ),
        (
            "wrong-endpoint",
            StoredCredentialHarness::Codex,
            "claude-local",
            ENROLLMENT,
        ),
        (
            "inactive",
            StoredCredentialHarness::Codex,
            "codex-local",
            OTHER,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let target = address(name);
        let row = SessionCredentialWrite::new(
            format!("019f0000-0000-7000-8000-00000000da0{index}")
                .parse()
                .unwrap(),
            machine_id.clone(),
            ORGANIZATION.to_owned(),
            enrollment.to_owned(),
            WORKSPACE.parse().unwrap(),
            program,
            "019f0000-0000-7000-8000-00000000da11".into(),
            endpoint.into(),
            target.session_id.clone(),
            vec![1; 32],
        )
        .unwrap();
        store
            .lock()
            .await
            .save_session_credential(&row, now)
            .await
            .unwrap();
        // A mismatched program or endpoint must get past the session-only lookup.
        assert_eq!(
            sessions
                .holds_active_credential(&target.session_id)
                .await
                .unwrap(),
            enrollment == ENROLLMENT
        );
        assert_eq!(
            sessions
                .is_admitted_interactive_session(&target, codex)
                .await
                .unwrap(),
            name == "valid",
            "{name}"
        );
    }
    let mut target = address("valid");
    assert!(
        !sessions
            .is_admitted_interactive_session(&target, InteractiveHarness::Claude)
            .await
            .unwrap()
    );
    target.machine_id = OTHER.parse().unwrap();
    assert_ne!(target.machine_id, machine_id);
    assert!(
        !sessions
            .is_admitted_interactive_session(&target, codex)
            .await
            .unwrap()
    );
}

struct FixtureKey;

impl KeychainAccess for FixtureKey {
    fn read_secret(&self, _: &str, _: &str) -> Result<Option<Vec<u8>>, KeychainAccessError> {
        Ok(Some(vec![0x71; 32]))
    }

    fn add_secret(&self, _: &str, _: &str, _: &[u8]) -> Result<(), KeychainAccessError> {
        Err(KeychainAccessError::Unavailable)
    }
}

fn approved_chat() -> SessionActionApprovalRecord {
    let at = "2030-03-17T17:46:40Z".parse().unwrap();
    let owner: workspace_ids::PersonId = "019f0000-0000-7000-8000-00000000b007".parse().unwrap();
    SessionActionApprovalRecord {
        approval_id: APPROVAL.parse().unwrap(),
        workspace_id: WORKSPACE.parse().unwrap(),
        workspace_name: "Design".to_owned().try_into().unwrap(),
        machine_id: MACHINE.parse().unwrap(),
        enrollment_id: ENROLLMENT.to_owned().try_into().unwrap(),
        owner_person_id: owner.clone(),
        subject: SessionApprovalSubject::SessionAdmission {
            agent_session_id: "chat-1".parse().unwrap(),
            harness: HarnessKind::Claude,
        },
        state: JoinRequestState::Approved,
        resolution_reason: Some(JoinRequestResolution::ManagerApproved),
        decided_by_person_id: Some(owner),
        decided_at: Some(at),
        consumed_at: None,
        created_at: at,
        updated_at: at,
        expires_at: "2030-03-18T17:46:40Z".parse().unwrap(),
    }
}

async fn admit_without_id(
    reply: SessionActionApprovalReply,
) -> (
    Result<InteractiveAdmissionStep, InteractiveAdmissionFailure>,
    usize,
) {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(router_clock::ManualClock::new(
        "2030-03-17T17:46:40Z".parse().unwrap(),
    ));
    let enrollment = WorkLinkEnrollment {
        organization_id: ORGANIZATION.to_owned().try_into().unwrap(),
        machine_id: MACHINE.parse().unwrap(),
        enrollment_id: ENROLLMENT.to_owned().try_into().unwrap(),
    };
    let mut client = LinkClient::new(enrollment.machine_id.clone(), clock.clone());
    let Some(ClientAction::Connect { attempt }) = client.poll_time() else {
        panic!("missing initial connection");
    };
    let lane = CentralCallHandle::default();
    lane.open_registered_for_test(clock.clone(), attempt.clone(), enrollment.clone());
    let port = CentralWorkPort::for_registered_test_lane(
        lane.clone(),
        EnrollmentPair::new(
            ORGANIZATION.parse().unwrap(),
            "https://central.example/".parse().unwrap(),
        )
        .unwrap(),
        enrollment.machine_id.clone(),
    );
    use codex_router_secret_store::data_key_custody::{DataKeyCreation, DataKeyCustody};
    let custody =
        KeychainDataKeyCustody::with_keychain(root.path().join("secrets"), Arc::new(FixtureKey));
    // Enrollment provisions the store identity before admission opens it read-only.
    custody.load(DataKeyCreation::MayCreate).await.unwrap();
    let credentials = InteractiveSessionCredentials::new(
        port,
        custody,
        Arc::new(tokio::sync::Mutex::new(
            switchboard_credentials_store::CredentialsStore::open_in_directory(root.path())
                .await
                .unwrap(),
        )),
        None,
        clock.clone(),
    );
    let request = InteractiveAdmissionRequest {
        session: serde_json::from_value(serde_json::json!({
            "endpoint":{"serviceId":"019f0000-0000-7000-8000-00000000b008","endpointId":"claude-local"},
            "sessionId":"chat-1"
        })).unwrap(),
        workspace_id: WORKSPACE.parse().unwrap(),
        harness: InteractiveHarness::Claude,
        approval_id: None,
    };
    let admission = credentials.admit(request);
    tokio::pin!(admission);
    let mut lookup = Some(reply);
    let mut registrations = 0;
    // A queued call wakes this future through its own reply. When storage
    // is in flight, wait for its wake instead of polling the lane in a loop.
    let result = std::future::poll_fn(|cx| {
        let result = admission.as_mut().poll(cx);
        if result.is_pending() {
            let answer = |call: &CentralCall| match call {
                    CentralCall::SessionActionApproval(call) => {
                        assert!(matches!(call.body, SessionActionApprovalOp::RequestSessionAdmission { .. }));
                        CentralCallReply::SessionActionApproval(Envelope {
                            target: call.target.clone(),
                            body: lookup.take().expect("duplicate admission request"),
                        })
                    }
                    CentralCall::RegisterFleetSession(call) => {
                        registrations += 1;
                        assert!(matches!(&call.body.creator, SessionCreator::SessionAdmissionApproval { approval_id } if approval_id.as_str() == APPROVAL));
                        CentralCallReply::RegisterFleetSession(Envelope {
                            target: call.target.clone(),
                            body: RegisterFleetSessionReply::Registered {
                                central_session_id: "019f0000-0000-7000-8000-00000000b009".parse().unwrap(),
                                address: workspace_ids::SessionRef {
                                    machine_id: enrollment.machine_id.clone(),
                                    session_id: "chat-1".parse().unwrap(),
                                },
                                secret: SessionSecret::from_bytes(&[0x32; 32]),
                            },
                        })
                    }
                    _ => panic!("unexpected admission RPC"),
                };
            let _answered = lane.take_and_answer_next_for_test(&attempt, clock.clone(), answer);
        }
        result
    }).await;
    assert!(lookup.is_none());
    assert_eq!(
        credentials
            .holds_credential(&"chat-1".parse().unwrap())
            .await
            .unwrap(),
        registrations == 1
    );
    (result, registrations)
}

#[tokio::test]
async fn approved_retry_registers_and_seals_once_without_an_explicit_id() {
    let (result, registrations) = admit_without_id(SessionActionApprovalReply::Status {
        approval: Box::new(approved_chat()),
    })
    .await;
    assert!(
        matches!(result, Ok(InteractiveAdmissionStep::Admitted(_))),
        "{result:?}"
    );
    assert_eq!(registrations, 1);
}

#[tokio::test]
async fn mismatched_or_spent_status_never_registers_a_chat() {
    let changes: [fn(&mut SessionActionApprovalRecord); 7] = [
        |row| row.machine_id = OTHER.parse().unwrap(),
        |row| row.enrollment_id = OTHER.to_owned().try_into().unwrap(),
        |row| row.workspace_id = OTHER.parse().unwrap(),
        |row| {
            row.subject = SessionApprovalSubject::SessionAdmission {
                agent_session_id: "chat-2".parse().unwrap(),
                harness: HarnessKind::Claude,
            }
        },
        |row| {
            row.subject = SessionApprovalSubject::SessionAdmission {
                agent_session_id: "chat-1".parse().unwrap(),
                harness: HarnessKind::Codex,
            }
        },
        |row| row.consumed_at = row.decided_at,
        |row| {
            row.state = JoinRequestState::Declined;
            row.resolution_reason = Some(JoinRequestResolution::ManagerDeclined);
        },
    ];
    for change in changes {
        let mut row = approved_chat();
        change(&mut row);
        row.check_outcome().unwrap();
        let reply = SessionActionApprovalReply::Status {
            approval: Box::new(row),
        };
        assert_eq!(
            admit_without_id(reply).await,
            (Err(InteractiveAdmissionFailure::CentralRefused), 0)
        );
    }
    let reply = SessionActionApprovalReply::Pending {
        approval: Box::new(approved_chat()),
    };
    assert_eq!(
        admit_without_id(reply).await,
        (Err(InteractiveAdmissionFailure::CentralRefused), 0)
    );
}
