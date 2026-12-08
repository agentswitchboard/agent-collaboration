//! `sessions/DEL-22` R57/V21 through the live provider supervisor: a provider
//! harness's own session title reaches Central over the real work link and a
//! signed-in person reads it; after the supervisor restarts (the Mac's work
//! link stays up), the new supervisor's first title, numbered from 1 again, is
//! refused as stale, reissued past Central's number, and replaces the title
//! the person reads; and when the session ends, its title lane ends with its
//! registration.
//!
//! Waits are bounded by attempts, never by wall-clock time: every attempt is
//! a real store read or Person link call, and running out fails the test.

use std::{sync::Arc, time::Duration};

use central_link_protocol::person_link_rpc::{
    WorkspaceMembershipReply, WorkspaceMembershipRequest,
};
use central_link_protocol::session_lifecycle_rpc::EndFleetSessionRpc;
use central_person_link_client::{
    PersonLinkClient,
    memberships::WorkspaceMembershipOutcome,
    test_support::{fixture_authority::FixturePerson, fixture_signin::ApprovalSignIn},
};
use central_storage::{SqlValue, Statement};
use collaboration_central_conformance::{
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
    AttachmentGeneration, EndFleetSession, EndFleetSessionReply, EndSessionTarget, RouterEndCause,
    SessionTitle,
};
use router_clock::{ManualClock, RuntimeClock};
use serde_json::{Value, json};
use switchboard_message_system::{
    CentralWorkOutcome, CloseReport,
    test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient},
};
use switchboard_session_registration::{OperatorWorkspaceSelection, ProviderStartAuthority};
use switchboard_session_store::ProviderRegistrationState;
use workspace_ids::CentralSessionId;

use super::tests::{HostConversationFixture, fixture_session_key_custody};
use crate::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript;

const SESSION: &str = "titled-provider-session";
const FIRST_TITLE: &str = "Title from the harness";
const RESTARTED_TITLE: &str = "Title after the Router restarted";

/// Store reads before a restarted supervisor must serve the session again.
const STARTUP_VALIDATION_ATTEMPTS: usize = 10_000;
/// Person link list calls before a title must be visible.
const PERSON_READ_ATTEMPTS: usize = 1_000;
/// Scheduler turns before a retired lane's task must have returned.
const LANE_EXIT_ATTEMPTS: usize = 10_000;

#[tokio::test]
async fn a_harness_title_reaches_central_across_a_supervisor_restart_and_its_lane_ends_with_the_session()
 {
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
    // it during a turn.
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

    // Assert 1: Central stores the harness title at the first number, and the
    // person reads it.
    until_listed(&mut person, &central_session_id, FIRST_TITLE).await;
    assert_eq!(
        stored_title(&central, &central_session_id).await,
        stored(FIRST_TITLE, 1)
    );
    host.supervisor.shutdown().await.unwrap();
    drop(host);

    // Act 2: a new supervisor on the same root restores the session; its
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

    // Assert 2: Central refused 1 as stale and stored the reissue at 2.
    until_listed(&mut person, &central_session_id, RESTARTED_TITLE).await;
    assert_eq!(
        stored_title(&central, &central_session_id).await,
        stored(RESTARTED_TITLE, 2)
    );

    // Act 3: the session ends at Central and the Host's next reconciliation
    // sweep settles its registration; no further title arrives.
    let producer = host.supervisor.inner.title_producer.get().unwrap().clone();
    let running = producer.running_title_lanes();
    assert!(producer.has_title_lane(&target));
    assert_eq!(*running.borrow(), 1, "the session's lane waits for a title");
    end_at_central(&mac.system, &central_session_id, &clock).await;
    let next_sweep = clock.monotonic_now().after(Duration::from_secs(30));
    clock.not_due_check_now(next_sweep).await;
    clock.advance(Duration::from_secs(30)).unwrap();

    // Assert 3: the registration's end retires the lane: its task returns and
    // its entry is gone, without another title or a supervisor shutdown.
    until_no_title_lanes(&running).await;
    assert!(!producer.has_title_lane(&target));
    assert!(matches!(
        host.store
            .lock()
            .await
            .provider_registration_state(&target)
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Ended { .. })
    ));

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

/// One turn in which the harness names the session `title`.
fn titled_turn(script: AcpFixtureScript, title: &str) -> AcpFixtureScript {
    script
        .expect_terminal_request("prompt", "session/prompt", json!({"sessionId":SESSION}))
        .send(session_update(
            &json!({"sessionUpdate":"session_info_update","title":title}),
        ))
        .send(session_update(
            &json!({"sessionUpdate":"agent_message_chunk",
            "content":{"type":"text","text":"Titled reply"}}),
        ))
        .respond("prompt", json!({"stopReason":"end_turn"}))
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
    titled_turn(script, FIRST_TITLE)
        .record_diagnostics(root.join("title-fixture-error"))
        .launch()
}

fn restarted_process_agent(root: &std::path::Path) -> crate::ExternalProviderLaunch {
    let script = initialized(AcpFixtureScript::new())
        .expect_request("load", "session/load", json!({"sessionId":SESSION}))
        .respond("load", mode_options("plan"));
    titled_turn(script, RESTARTED_TITLE)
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
        .inner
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

/// The person ends the session at Central over the Mac's registered work link.
async fn end_at_central(
    mac: &switchboard_message_system::MessageSystem,
    session: &CentralSessionId,
    clock: &ManualClock,
) {
    let calls = mac.central_calls();
    let link = calls.registered_link().unwrap();
    let organization_id = link.enrollment().organization_id.clone();
    let ended = calls
        .call_on::<EndFleetSessionRpc>(
            &link,
            organization_id,
            EndFleetSession {
                target: EndSessionTarget::CentralId {
                    session_id: session.clone(),
                    attachment_generation: AttachmentGeneration::INITIAL,
                },
                cause: RouterEndCause::EndedForGood {},
            },
            clock.monotonic_now().after(Duration::from_secs(5)),
        )
        .await;
    let CentralWorkOutcome::Answered(EndFleetSessionReply::Settled { .. }) = ended else {
        panic!("Central must settle the titled session");
    };
}

/// Waits, bounded by scheduler turns, until no title lane task is running.
async fn until_no_title_lanes(running: &tokio::sync::watch::Receiver<usize>) {
    for _ in 0..LANE_EXIT_ATTEMPTS {
        if *running.borrow() == 0 {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!(
        "the ended session's title lane still runs after {LANE_EXIT_ATTEMPTS} scheduler turns ({} running)",
        *running.borrow()
    );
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
