//! `sessions/DEL-22` R57/V21 through the live provider supervisor: a provider
//! harness's own session title reaches Central over the real work link and a
//! signed-in person reads it. Each title's lane leaves once Central has
//! settled it, so an idle session holds no task; the next title opens a fresh
//! lane numbered from 1, which Central refuses as stale and the lane reissues
//! past Central's number. The same holds after the supervisor restarts (the
//! Mac's work link stays up). When the session moves to another enrolled Mac
//! while this one stays enrolled, this Router holds no title task for it.
//!
//! Waits are bounded by attempts, never by wall-clock time: every attempt is
//! a real store read, Person link call or scheduler turn, and running out
//! fails the test.

use std::sync::Arc;

use central_link_protocol::person_link_rpc::{
    WorkspaceMembershipReply, WorkspaceMembershipRequest,
};
use central_link_protocol::{DataFrame, LinkFrame};
use central_person_link_client::{
    PersonLinkClient,
    memberships::WorkspaceMembershipOutcome,
    test_support::{fixture_authority::FixturePerson, fixture_signin::ApprovalSignIn},
};
use central_storage::{SqlValue, Statement};
use collaboration_central_conformance::{
    approval_link_scenarios::receive_frame,
    portable_session_scenarios::{
        MACHINE_B, call_person_reattach_auth, owner_with_fresh_2fa, reattach_raw,
        unwrap_auth_reply, uuid_key,
    },
    session_link_scenarios::SESSION_WORKSPACE,
    signin_fixtures::{
        ORGANIZATION, OWNER, OWNER_SUBJECT, POLICY, Person, SESSION as SIGNIN_SESSION,
        person_link::{LinkRoute, client_link_bearer},
    },
};
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationCreateRequest, ConversationLoadRequest, ConversationOperationSettlement,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest, ConversationPromptRequest,
    MessageContent, MessageDelivery, OperationId, ProviderIdentity, ProviderRequestedPolicy,
    ProviderRequestedSettings, RouterAccess, SessionRef,
};
use fleet_identity_protocol::{
    AttachmentGeneration, AuthorizeSessionReattachment, AuthorizeSessionReattachmentReply,
    ReattachSessionReply, SessionTitle,
};
use reqwest_websocket::{RequestBuilderExt, WebSocket};
use router_clock::{ManualClock, RuntimeClock};
use serde_json::{Value, json};
use switchboard_message_system::{
    CloseReport,
    test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient},
};
use switchboard_session_registration::{
    OperatorWorkspaceSelection, ProviderStartAuthority, SessionTitleProducer,
};
use switchboard_session_store_contracts::ProviderRegistrationState;
use workspace_ids::{CentralSessionId, MachineId};

use super::tests::{HostConversationFixture, fixture_session_key_custody};
use crate::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript;

const SESSION: &str = "titled-provider-session";
/// The session's agent session id on the Mac it moves to.
const MOVED_SESSION: &str = "titled-session-on-b";
const FIRST_TITLE: &str = "Title from the harness";
const SECOND_TITLE: &str = "Title after the session sat idle";
const RESTARTED_TITLE: &str = "Title after the Router restarted";

/// Store reads before a restarted supervisor must serve the session again.
const STARTUP_VALIDATION_ATTEMPTS: usize = 10_000;
/// Person link list calls before a title must be visible.
const PERSON_READ_ATTEMPTS: usize = 1_000;
/// Scheduler turns before a retired lane's task must have returned.
const LANE_EXIT_ATTEMPTS: usize = 10_000;

#[tokio::test]
async fn harness_titles_reach_central_and_no_title_task_outlives_its_title_or_a_move() {
    // Arrange: real Tokio Central, an enrolled Mac on its work link, and the
    // Owner signed in on a Person link as a member of the session workspace.
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let central_ref = &central;
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "host-title",
        clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, token) = central_ref
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf71")
                .await
                .unwrap();
            (
                enrollment.parse().unwrap(),
                switchboard_machine_enrollment::SecretValue::new(token).unwrap(),
            )
        },
    )
    .await;
    central
        .allow_session_workspace(enrolled.address.machine_id.as_str())
        .await
        .unwrap();
    let address = switchboard_central_link::DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .unwrap();
    let mac = enrolled
        .start(
            address,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;
    let signin = owner_sign_in(&central, clock.clone()).await;
    let mut person = signin.client();
    join_session_workspace(&mut person).await;
    let host_root = tempfile::tempdir().unwrap();
    let custody = fixture_session_key_custody(enrolled.root());

    // Act 1: the first supervisor creates the session and the harness names
    // it during a turn; no title follows for a while.
    let host = HostConversationFixture::start_with_launch(
        host_root.path(),
        &mac.system,
        clock.clone(),
        custody.clone(),
        first_process_agent(host_root.path()),
    )
    .await;
    host.supervisor
        .start_central_registration_reconciliation(mac.system.status())
        .await;
    let target = SessionRef {
        endpoint: host.binding.endpoint.clone(),
        session_id: SESSION.to_owned().try_into().unwrap(),
    };
    create_session(&host, host_root.path()).await;
    run_turn(&host, &target, host_root.path(), "title-fixture-error").await;
    let central_session_id = registered_session(&host, &target).await;

    // Assert 1: Central stores the harness title at the first number, the
    // person reads it, and the settled lane leaves: no task, no entry.
    until_listed(&mut person, &central_session_id, FIRST_TITLE).await;
    assert_eq!(
        stored_title(&central, &central_session_id).await,
        stored(FIRST_TITLE, 1)
    );
    until_no_title_lane(title_producer(&host), &target).await;

    // Act 2: the harness renames the idle session; a fresh lane numbers the
    // title 1 again.
    run_turn(&host, &target, host_root.path(), "title-fixture-error").await;

    // Assert 2: Central refused 1 as stale, the lane reissued at 2, and then
    // it left.
    until_listed(&mut person, &central_session_id, SECOND_TITLE).await;
    assert_eq!(
        stored_title(&central, &central_session_id).await,
        stored(SECOND_TITLE, 2)
    );
    until_no_title_lane(title_producer(&host), &target).await;
    host.supervisor.shutdown().await.unwrap();
    drop(host);

    // Act 3: a new supervisor on the same root restores the session; its
    // fresh projection numbers the harness's next title 1.
    let host = HostConversationFixture::start_with_launch(
        host_root.path(),
        &mac.system,
        clock.clone(),
        custody,
        restarted_process_agent(host_root.path()),
    )
    .await;
    host.supervisor
        .start_central_registration_reconciliation(mac.system.status())
        .await;
    until_startup_validated(&host, &target).await;
    load_session(&host, &target, host_root.path()).await;
    run_turn(&host, &target, host_root.path(), "restart-fixture-error").await;

    // Assert 3: Central refused 1 as stale and stored the reissue at 3; the
    // restarted supervisor's lane left too.
    until_listed(&mut person, &central_session_id, RESTARTED_TITLE).await;
    assert_eq!(
        stored_title(&central, &central_session_id).await,
        stored(RESTARTED_TITLE, 3)
    );
    until_no_title_lane(title_producer(&host), &target).await;

    // Act 4: the Owner moves the active session to a second enrolled Mac.
    // This Mac stays enrolled and linked, and no later title arrives.
    let moved_generation = move_to_second_mac(&central, &clock, &central_session_id).await;

    // Assert 4: the session now lives on the second Mac, this Router still
    // holds its registration (nothing ended), and it holds no title task.
    assert_eq!(
        moved_generation,
        AttachmentGeneration::try_from(2_u64).unwrap()
    );
    let listed = person.list_sessions(None).await.unwrap();
    let moved = listed
        .iter()
        .find(|listed| listed.central_session_id == central_session_id)
        .unwrap();
    assert_eq!(
        moved.read_address.machine_id,
        MACHINE_B.parse::<MachineId>().unwrap()
    );
    assert_eq!(moved.attachment_generation, moved_generation);
    assert!(matches!(
        host.store
            .lock()
            .await
            .provider_registration_state(&target)
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Registered { .. })
    ));
    let producer = title_producer(&host);
    assert!(!producer.has_title_lane(&target));
    assert_eq!(*producer.running_title_lanes().borrow(), 0);

    host.supervisor.shutdown().await.unwrap();
    drop(host);
    drop(person);
    signin.close().await;
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}

fn initialized(script: AcpFixtureScript) -> AcpFixtureScript {
    script
        .expect_request("init", "initialize", json!({"protocolVersion":1}))
        .respond(
            "init",
            json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true},
                "agentInfo":{"name":"session-title-fixture","version":"1"}}),
        )
}

/// One turn, answering the prompt request named `prompt`, in which the
/// harness names the session `title`.
fn titled_turn(script: AcpFixtureScript, prompt: &str, title: &str) -> AcpFixtureScript {
    script
        .expect_terminal_request(prompt, "session/prompt", json!({"sessionId":SESSION}))
        .send(session_update(
            &json!({"sessionUpdate":"session_info_update","title":title}),
        ))
        .send(session_update(
            &json!({"sessionUpdate":"agent_message_chunk",
            "content":{"type":"text","text":"Titled reply"}}),
        ))
        .respond(prompt, json!({"stopReason":"end_turn"}))
}

/// The agent's one setting: its mode, currently `current`.
fn mode_options(current: &str) -> Value {
    json!({"configOptions":[{
        "id":"mode","name":"Mode","category":"mode","type":"select","currentValue":current,
        "options":[{"value":"plan","name":"Plan"},{"value":"default","name":"Default"}]
    }]})
}

fn first_process_agent(root: &std::path::Path) -> crate::ExternalProviderLaunch {
    let mut created = mode_options("default");
    created["sessionId"] = json!(SESSION);
    let script = initialized(AcpFixtureScript::new())
        .expect_request("start", "session/new", json!({}))
        .respond("start", created)
        .expect_request(
            "mode",
            "session/set_config_option",
            json!({"sessionId":SESSION,"configId":"mode","value":"plan"}),
        )
        .respond("mode", mode_options("plan"));
    titled_turn(
        titled_turn(script, "first-prompt", FIRST_TITLE),
        "second-prompt",
        SECOND_TITLE,
    )
    .record_diagnostics(root.join("title-fixture-error"))
    .launch()
}

fn restarted_process_agent(root: &std::path::Path) -> crate::ExternalProviderLaunch {
    let script = initialized(AcpFixtureScript::new())
        .expect_request("load", "session/load", json!({"sessionId":SESSION}))
        .respond("load", mode_options("plan"));
    titled_turn(script, "restarted-prompt", RESTARTED_TITLE)
        .record_diagnostics(root.join("restart-fixture-error"))
        .launch()
}

fn session_update(update: &Value) -> Value {
    json!({"jsonrpc":"2.0","method":"session/update",
        "params":{"sessionId":SESSION,"update":update}})
}

fn operator() -> ProviderIdentity {
    serde_json::from_value(json!({"humanId":"title-test-operator"})).unwrap()
}

fn assert_fixture_healthy(root: &std::path::Path, diagnostics: &str) {
    let path = root.join(diagnostics);
    assert!(
        !path.exists(),
        "{}",
        std::fs::read_to_string(&path).unwrap_or_default()
    );
}

async fn create_session(host: &HostConversationFixture, root: &std::path::Path) {
    let operation_id = OperationId::generate();
    let request = ConversationCreateRequest {
        operation_id: operation_id.clone(),
        endpoint: host.binding.endpoint.clone(),
        generation: None,
        working_directory: root.display().to_string().try_into().unwrap(),
        created_by: operator(),
        approver: operator(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        settings: Some(ProviderRequestedSettings {
            mode: Some("plan".to_owned()),
            ..Default::default()
        }),
        work_roots: Vec::new(),
        target_machine_id: None,
        full_access_approval_id: None,
    };
    let admitted = host
        .supervisor
        .services
        .central_start_admission
        .get()
        .unwrap()
        .admit_fixture_start(
            request,
            ProviderStartAuthority::Operator {
                workspace: OperatorWorkspaceSelection::Named(SESSION_WORKSPACE.parse().unwrap()),
            },
        )
        .unwrap_or_else(|error| panic!("{}", error.message()));
    host.supervisor.create_admitted(admitted).await.unwrap();
    let created = wait(host, operation_id, root, "title-fixture-error").await;
    assert!(
        matches!(
            &created,
            ConversationOperationWaitOutput::Available {
                settlement: ConversationOperationSettlement::Created { .. }
            }
        ),
        "{created:?}"
    );
}

async fn load_session(host: &HostConversationFixture, target: &SessionRef, root: &std::path::Path) {
    let operation_id = OperationId::generate();
    host.supervisor
        .load(ConversationLoadRequest {
            operation_id: operation_id.clone(),
            target: target.clone(),
            generation: None,
            working_directory: root.display().to_string().try_into().unwrap(),
            requested_by: operator(),
            approver: operator(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
        })
        .await
        .unwrap();
    let loaded = wait(host, operation_id, root, "restart-fixture-error").await;
    assert!(
        matches!(
            &loaded,
            ConversationOperationWaitOutput::Available {
                settlement: ConversationOperationSettlement::Loaded { .. }
            }
        ),
        "{loaded:?}"
    );
}

async fn run_turn(
    host: &HostConversationFixture,
    target: &SessionRef,
    root: &std::path::Path,
    diagnostics: &str,
) {
    let operation_id = OperationId::generate();
    host.supervisor
        .prompt(ConversationPromptRequest {
            delivery: MessageDelivery::Auto,
            operation_id: operation_id.clone(),
            input_id: None,
            target: target.clone(),
            generation: None,
            requested_by: operator(),
            approver: operator(),
            prompt: MessageContent::HumanUser {
                text: "Name this session".to_owned().try_into().unwrap(),
            },
        })
        .await
        .unwrap();
    let turn = wait(host, operation_id, root, diagnostics).await;
    assert!(
        matches!(
            &turn,
            ConversationOperationWaitOutput::Available {
                settlement: ConversationOperationSettlement::PromptCompleted { .. }
            }
        ),
        "{turn:?}"
    );
}

async fn wait(
    host: &HostConversationFixture,
    operation_id: OperationId,
    root: &std::path::Path,
    diagnostics: &str,
) -> ConversationOperationWaitOutput {
    host.supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id,
            timeout_seconds: 30.try_into().unwrap(),
        })
        .await
        .unwrap_or_else(|error| {
            assert_fixture_healthy(root, diagnostics);
            panic!("the operation failed: {error:?}");
        })
        .output
}

async fn registered_session(
    host: &HostConversationFixture,
    target: &SessionRef,
) -> CentralSessionId {
    let Some(ProviderRegistrationState::Registered { binding, .. }) = host
        .store
        .lock()
        .await
        .provider_registration_state(target)
        .await
        .unwrap()
    else {
        panic!("the created session has no Central registration");
    };
    binding.central_session_id
}

/// Waits, bounded by store reads, until the restarted supervisor's startup
/// reconciliation has validated the session's binding, so its registered row
/// is served again.
async fn until_startup_validated(host: &HostConversationFixture, target: &SessionRef) {
    for _ in 0..STARTUP_VALIDATION_ATTEMPTS {
        let record = host
            .store
            .lock()
            .await
            .session_record(target)
            .await
            .unwrap();
        if record.is_some() {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!(
        "the restarted supervisor never served the session within {STARTUP_VALIDATION_ATTEMPTS} store reads"
    );
}

fn title_producer(host: &HostConversationFixture) -> &SessionTitleProducer {
    host.supervisor.services.title_producer.get().unwrap()
}

/// Waits, bounded by scheduler turns, until the settled title's lane has
/// left: no lane task runs and `target` has no lane entry. Nothing else is
/// sent, and the supervisor keeps running.
async fn until_no_title_lane(producer: &SessionTitleProducer, target: &SessionRef) {
    let running = producer.running_title_lanes();
    for _ in 0..LANE_EXIT_ATTEMPTS {
        if *running.borrow() == 0 && !producer.has_title_lane(target) {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!(
        "the settled title's lane still runs after {LANE_EXIT_ATTEMPTS} scheduler turns ({} running, entry kept: {})",
        *running.borrow(),
        producer.has_title_lane(target)
    );
}

/// The Owner authorizes moving the session to a second enrolled Mac, and
/// that Mac claims it over its own work link. The first Mac is not told to
/// do anything. Returns the session's new attachment generation.
async fn move_to_second_mac(
    central: &MachineLinkFixture,
    clock: &ManualClock,
    session: &CentralSessionId,
) -> AttachmentGeneration {
    let organization = &central.organization_id;
    let (enrollment, bearer) = central
        .grant_machine(MACHINE_B, &uuid_key(0xd22f1))
        .await
        .unwrap();
    central.allow_session_workspace(MACHINE_B).await.unwrap();
    let mut owner = connect_owner(central, clock).await;
    let mut second_mac = connect_machine(central, &bearer).await;
    let request = AuthorizeSessionReattachment {
        operation_id: uuid_key(0xd22f2).parse().unwrap(),
        central_session_id: session.clone(),
        target_machine_id: MACHINE_B.parse().unwrap(),
        target_enrollment_id: enrollment.try_into().unwrap(),
        target_agent_session_id: MOVED_SESSION.parse().unwrap(),
        expected_attachment_generation: AttachmentGeneration::INITIAL,
    };
    let authorized = call_person_reattach_auth(&mut owner, organization, request, 0xd22f3)
        .await
        .unwrap();
    let AuthorizeSessionReattachmentReply::Authorized {
        authorization_id, ..
    } = unwrap_auth_reply(authorized, organization).unwrap()
    else {
        panic!("the Owner must be able to authorize the move");
    };
    let reattached = reattach_raw(
        &mut second_mac,
        organization,
        authorization_id,
        MOVED_SESSION,
        0xd22f4,
    )
    .await
    .unwrap();
    let ReattachSessionReply::Reattached {
        attachment_generation,
        ..
    } = reattached
    else {
        panic!("the second Mac must claim the session: {reattached:?}");
    };
    attachment_generation
}

/// The Owner's own Person link, with a fresh second factor.
async fn connect_owner(central: &MachineLinkFixture, clock: &ManualClock) -> WebSocket {
    let now = clock.utc_now().timestamp();
    let owner = owner_with_fresh_2fa(&central.organization_id, now).unwrap();
    let bearer = client_link_bearer(&owner, LinkRoute::Cli, now, 300, 600).unwrap();
    central
        .client()
        .unwrap()
        .get(format!(
            "{}/v1/organizations/{}/ws/cli",
            central.origin(),
            central.organization_id.as_str()
        ))
        .upgrade()
        .protocols(["switchboard.v1".to_owned(), format!("bearer.{bearer}")])
        .send()
        .await
        .unwrap()
        .into_websocket()
        .await
        .unwrap()
}

/// A second Mac's work link, after Central's welcome.
async fn connect_machine(central: &MachineLinkFixture, bearer: &str) -> WebSocket {
    let mut socket = central
        .client()
        .unwrap()
        .get(central.url(central.organization_id.as_str()))
        .bearer_auth(bearer)
        .upgrade()
        .send()
        .await
        .unwrap()
        .into_websocket()
        .await
        .unwrap();
    assert!(matches!(
        receive_frame(&mut socket).await.unwrap(),
        LinkFrame::Data(DataFrame::Welcome { .. })
    ));
    socket
}

/// The Owner, signed in with a fresh second factor and the Owner's
/// `workspace:joinAny`.
async fn owner_sign_in(central: &MachineLinkFixture, clock: Arc<ManualClock>) -> ApprovalSignIn {
    let runtime = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap();
    for floor in [
        json!({"kind":"organization", "organizationId":ORGANIZATION, "revision":3,
            "state":"active", "permissionPolicyDigest":POLICY}),
        json!({"kind":"person", "organizationId":ORGANIZATION, "personId":OWNER,
            "subjectId":OWNER_SUBJECT, "revision":4, "state":"active"}),
    ] {
        runtime
            .deliver_authorization_revision(&serde_json::from_value(floor).unwrap())
            .await
            .unwrap();
    }
    ApprovalSignIn::start(
        clock,
        central.origin(),
        FixturePerson {
            organization: ORGANIZATION,
            person: OWNER,
            subject: OWNER_SUBJECT,
            policy: POLICY,
            session: SIGNIN_SESSION,
        },
        |now, _| {
            let mut person = Person::owner(ORGANIZATION, now).unwrap();
            person.second_factor_at = Some(now - 30);
            person.permissions.push("workspace:joinAny".to_owned());
            client_link_bearer(&person, LinkRoute::Cli, now, 300, 600).unwrap()
        },
    )
    .await
}

async fn join_session_workspace(person: &mut PersonLinkClient) {
    let joined = person
        .workspace_membership(WorkspaceMembershipRequest::JoinWorkspaceAsOwner {
            operation_id: "019f0000-0000-7000-8000-00000000cf72".parse().unwrap(),
            workspace_id: SESSION_WORKSPACE.parse().unwrap(),
        })
        .await
        .unwrap();
    assert!(
        matches!(
            joined,
            WorkspaceMembershipOutcome::Reply(WorkspaceMembershipReply::Member { .. })
        ),
        "{joined:?}"
    );
}

/// Waits, bounded by Person link calls, until the person's session list shows
/// `title` for `session`. Each attempt is a full answered list call.
async fn until_listed(person: &mut PersonLinkClient, session: &CentralSessionId, title: &str) {
    for _ in 0..PERSON_READ_ATTEMPTS {
        let sessions = person.list_sessions(None).await.unwrap();
        if sessions.iter().any(|listed| {
            &listed.central_session_id == session
                && listed.title.as_ref().map(SessionTitle::as_str) == Some(title)
        }) {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the person never read the title {title:?} within {PERSON_READ_ATTEMPTS} list calls");
}

fn stored(title: &str, title_seq: i64) -> Vec<Vec<SqlValue>> {
    vec![vec![
        SqlValue::Text(title.to_owned()),
        SqlValue::Integer(title_seq.try_into().unwrap()),
    ]]
}

async fn stored_title(
    central: &MachineLinkFixture,
    session: &CentralSessionId,
) -> Vec<Vec<SqlValue>> {
    central
        .host
        .central(&central.organization_id)
        .await
        .unwrap()
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT title, title_seq FROM actor_machine_sessions WHERE central_session_id=?",
            args: vec![SqlValue::Text(session.as_str().to_owned())],
        })
        .await
        .unwrap()
        .rows
}
