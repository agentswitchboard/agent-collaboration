//! V16 through the private Host start seam, a scripted provider, and real Tokio Central.
use std::{path::Path, sync::Arc};

use central_link_protocol::session_lifecycle_rpc::EndFleetSessionRpc;
use central_person_link_client::{
    machines::{MachineAllowanceState, SetMachineWorkspaceAllowanceResult},
    test_support::{fixture_authority::FixturePerson, fixture_signin::ApprovalSignIn},
};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_conformance::{
    session_link_scenarios::SESSION_WORKSPACE,
    signin_fixtures::{
        ORGANIZATION, OWNER, OWNER_SUBJECT, POLICY, Person, SESSION,
        person_link::{LinkRoute, client_link_bearer},
    },
};
use collaboration_central_tokio::{ObjectStorage, test_support::start_session_link_fixture};
use collaboration_contracts::{ProviderConversationBackend, SessionEventHub, SessionEventHubError};
use collaboration_protocol::{
    ConversationCreateRequest, ConversationOperationFailureKind, ConversationOperationFailureStage,
    ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, OperationId, ProviderIdentity, ProviderOperationEffect,
    ProviderRequestedPolicy, ProviderRequestedSettings, RouterAccess, SessionId, SessionRef,
};
use provider_session_machines::session_lifecycle_machine::SessionLifecycle;
use router_clock::{ManualClock, RuntimeClock};
use serde::Deserialize;
use serde_json::json;
use switchboard_message_system::{
    CloseReport,
    test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient},
};
use switchboard_session_store::{
    ProviderRegistrationState, ProviderSessionBinding, ProviderSessionEnding,
};
use workspace_ids::WorkspaceId;

use super::tests::{HostConversationFixture, fixture_session_key_custody, start_register_wire_tap};
use switchboard_session_registration::{OperatorWorkspaceSelection, ProviderStartAuthority};

const OVERRIDE_WORKSPACE: &str = "019f0000-0000-7000-8000-00000000c5f1";
const COLLABORATION: &str = "019f0000-0000-7000-8000-00000000cf54";
const WORKSPACE_NOT_ALLOWED: &str = "this Mac has no current allowance for the selected workspace";
const COLLABORATION_REQUIRED: &str =
    "the delegate workspace requires bilateral collaboration with its parent workspace";

#[tokio::test]
async fn managed_workspace_withdrawal_keeps_the_provider_live_and_refuses_new_registrations() {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let central_ref = &central;
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "host-workspace",
        clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, token) = central_ref
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf53")
                .await
                .unwrap();
            (
                enrollment.parse().unwrap(),
                switchboard_machine_enrollment::SecretValue::new(token).unwrap(),
            )
        },
    )
    .await;
    let machine_id = enrolled.address.machine_id.clone();
    let original: WorkspaceId = SESSION_WORKSPACE.parse().unwrap();
    let alternative: WorkspaceId = OVERRIDE_WORKSPACE.parse().unwrap();
    central
        .allow_session_workspace(machine_id.as_str())
        .await
        .unwrap();
    let organization = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap();
    let workspace_store = organization.runtime().statement_host();
    // Seed the alternate directory row and later the bilateral relation as
    // fixture preconditions. The allowance changes below use PersonLink.
    seed_fixture_row(
        workspace_store,
        "INSERT INTO directory_workspaces
            (workspace_id,name,state,created_at,updated_at) VALUES (?,'Delegate workspace','active',?,?)",
        &[OVERRIDE_WORKSPACE, "2030-03-17T17:46:40.000Z", "2030-03-17T17:46:40.000Z"],
    ).await;
    let (address, wire) = start_register_wire_tap(
        central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
        central.organization_id.as_str(),
        None,
    )
    .await;
    let mac = enrolled
        .start(
            address,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;
    assert_unavailable_defaults(&mac.system, &clock, enrolled.root()).await;
    let host_root = tempfile::tempdir().unwrap();
    std::fs::write(
        crate::router_settings_path(host_root.path()),
        json!({"sessions":{"defaultWorkspaceId":SESSION_WORKSPACE}}).to_string(),
    )
    .unwrap();
    let host = HostConversationFixture::start(
        host_root.path(),
        &mac.system,
        clock.clone(),
        fixture_session_key_custody(enrolled.root()),
    )
    .await;
    host.supervisor
        .start_central_registration_reconciliation(mac.system.status())
        .await;

    let parent = start_created(&host, host_root.path(), router_default()).await;
    let parent_binding = assert_registered_workspace(&host, &parent, &original).await;
    assert_central_workspace(workspace_store, &parent_binding, &original, None).await;
    let parent_lifecycle = host
        .supervisor
        .owner_session_snapshot(&parent)
        .unwrap()
        .lifecycle;
    assert!(matches!(parent_lifecycle, SessionLifecycle::Live { .. }));

    let inherited = start_created(&host, host_root.path(), creator(&parent, None, true)).await;
    let inherited_binding = assert_registered_workspace(&host, &inherited, &original).await;
    assert_central_workspace(
        workspace_store,
        &inherited_binding,
        &original,
        Some(&parent_binding),
    )
    .await;

    assert_refused(
        &host,
        host_root.path(),
        workspace_store,
        creator(&parent, Some(&alternative), true),
        WORKSPACE_NOT_ALLOWED,
    )
    .await;

    for floor in [
        json!({"kind":"organization", "organizationId":ORGANIZATION, "revision":3,
            "state":"active", "permissionPolicyDigest":POLICY}),
        json!({"kind":"person", "organizationId":ORGANIZATION, "personId":OWNER,
            "subjectId":OWNER_SUBJECT, "revision":4, "state":"active"}),
    ] {
        organization
            .deliver_authorization_revision(&serde_json::from_value(floor).unwrap())
            .await
            .unwrap();
    }
    let signin = ApprovalSignIn::start(
        clock.clone(),
        central.origin(),
        FixturePerson {
            organization: ORGANIZATION,
            person: OWNER,
            subject: OWNER_SUBJECT,
            policy: POLICY,
            session: SESSION,
        },
        |now, _| {
            let mut person = Person::owner(ORGANIZATION, now).unwrap();
            person.second_factor_at = Some(now - 30);
            person.permissions.extend([
                "workspaceAdmin:allowMachine".to_owned(),
                "workspaceAdmin:withdrawMachine".to_owned(),
            ]);
            client_link_bearer(&person, LinkRoute::Cli, now, 300, 600).unwrap()
        },
    )
    .await;
    let mut person = signin.client();
    let active = person
        .set_machine_workspace_allowance(
            machine_id.clone(),
            alternative.clone(),
            MachineAllowanceState::Active,
        )
        .await
        .unwrap();
    assert!(
        matches!(
            &active, SetMachineWorkspaceAllowanceResult::Applied { allowance }
                if allowance.workspace_id == alternative && allowance.state == MachineAllowanceState::Active
        ),
        "{active:?}"
    );
    let named = start_created(&host, host_root.path(), operator(&alternative)).await;
    let named_binding = assert_registered_workspace(&host, &named, &alternative).await;
    assert_central_workspace(workspace_store, &named_binding, &alternative, None).await;
    assert_refused(
        &host,
        host_root.path(),
        workspace_store,
        creator(&parent, Some(&alternative), true),
        COLLABORATION_REQUIRED,
    )
    .await;

    seed_fixture_row(
        workspace_store,
        "INSERT INTO workspace_collaborations
            (collaboration_id,workspace_a_id,workspace_b_id,state,created_at,updated_at)
         VALUES (?,?,?,'active',?,?)",
        &[
            COLLABORATION,
            SESSION_WORKSPACE,
            OVERRIDE_WORKSPACE,
            "2030-03-17T17:46:40.000Z",
            "2030-03-17T17:46:40.000Z",
        ],
    )
    .await;
    let overridden = start_created(
        &host,
        host_root.path(),
        creator(&parent, Some(&alternative), true),
    )
    .await;
    let overridden_binding = assert_registered_workspace(&host, &overridden, &alternative).await;
    assert_central_workspace(
        workspace_store,
        &overridden_binding,
        &alternative,
        Some(&parent_binding),
    )
    .await;
    let other_parent = start_created(
        &host,
        host_root.path(),
        creator(&parent, Some(&alternative), false),
    )
    .await;
    let other_binding = assert_registered_workspace(&host, &other_parent, &alternative).await;
    assert_central_workspace(workspace_store, &other_binding, &alternative, None).await;

    let link = mac.system.central_calls().registered_link().unwrap();
    let withdrawn = person
        .set_machine_workspace_allowance(
            machine_id,
            original.clone(),
            MachineAllowanceState::Withdrawn,
        )
        .await
        .unwrap();
    assert!(
        matches!(
            &withdrawn, SetMachineWorkspaceAllowanceResult::Applied { allowance }
                if allowance.workspace_id == original && allowance.state == MachineAllowanceState::Withdrawn
        ),
        "{withdrawn:?}"
    );

    // An operator cannot register a new ordinary session in the withdrawn
    // workspace. A still-admitted creator cannot delegate across into it,
    // and a withdrawn creator cannot delegate into an allowed workspace.
    for authority in [
        operator(&original),
        creator(&other_parent, Some(&original), true),
        creator(&parent, Some(&alternative), true),
    ] {
        assert_refused(
            &host,
            host_root.path(),
            workspace_store,
            authority,
            WORKSPACE_NOT_ALLOWED,
        )
        .await;
    }
    assert_eq!(mac.system.central_calls().registered_link().unwrap(), link);
    assert_eq!(
        host.supervisor
            .owner_session_snapshot(&parent)
            .unwrap()
            .lifecycle,
        parent_lifecycle
    );
    assert_eq!(
        assert_registered_workspace(&host, &parent, &original).await,
        parent_binding
    );
    assert_central_workspace(workspace_store, &parent_binding, &original, None).await;

    let board_parent = ProviderIdentity::session_to_board(&parent).unwrap();
    let hub = &host.supervisor.inner.owner_hub;
    let mut attachment = hub.attach(board_parent.clone()).await.unwrap();
    let mut owner_state = host
        .supervisor
        .owner_door(&parent.endpoint)
        .unwrap()
        .existing(&parent)
        .unwrap()
        .snapshots();
    let ending = mac
        .system
        .central_calls()
        .call_on::<EndFleetSessionRpc>(
            &link,
            link.enrollment().organization_id.clone(),
            fleet_identity_protocol::EndFleetSession {
                target: fleet_identity_protocol::EndSessionTarget::CentralId {
                    session_id: parent_binding.central_session_id,
                    attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
                },
                cause: fleet_identity_protocol::RouterEndCause::EndedForGood {},
            },
            clock
                .monotonic_now()
                .after(std::time::Duration::from_secs(5)),
        )
        .await;
    assert!(matches!(
        ending,
        switchboard_message_system::CentralWorkOutcome::Answered(
            fleet_identity_protocol::EndFleetSessionReply::Settled { .. }
        )
    ));
    let next_sweep = clock
        .monotonic_now()
        .after(std::time::Duration::from_secs(30));
    clock.not_due_check_now(next_sweep).await;
    clock.advance(std::time::Duration::from_secs(30)).unwrap();
    loop {
        let item = attachment.receiver.recv().await.unwrap();
        if matches!(
            item.event,
            session_event_model::SessionEvent::ResyncRequired { .. }
        ) {
            break;
        }
    }
    assert!(matches!(
        attachment.receiver.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Closed)
    ));
    drop(
        owner_state
            .wait_for(|snapshot| matches!(snapshot.lifecycle, SessionLifecycle::NotLoaded { .. }))
            .await
            .unwrap(),
    );
    assert!(matches!(
        hub.attach(board_parent).await,
        Err(SessionEventHubError::SessionNotFound)
    ));

    drop(person);
    signin.close().await;
    host.supervisor.shutdown().await.unwrap();
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    let frames = wire.await.unwrap();
    for (session, workspace) in [(parent, original), (named, alternative)] {
        let session_id = String::from(session.session_id).try_into().unwrap();
        assert_eq!(
            frames
                .initial_workspaces
                .iter()
                .filter(|(id, _)| id == &session_id)
                .collect::<Vec<_>>(),
            vec![&(session_id, Some(workspace))],
        );
    }
    assert!(
        frames
            .initial_workspaces
            .iter()
            .all(|(_, workspace)| workspace.is_some())
    );
    central.close().await.unwrap();
}

use defaults_fixture::assert_unavailable_defaults;

#[path = "managed_workspace_defaults_fixture.rs"]
mod defaults_fixture;

fn operator(workspace: &WorkspaceId) -> ProviderStartAuthority {
    ProviderStartAuthority::Operator {
        workspace: OperatorWorkspaceSelection::Named(workspace.clone()),
    }
}

fn router_default() -> ProviderStartAuthority {
    ProviderStartAuthority::Operator {
        workspace: OperatorWorkspaceSelection::RouterDefault,
    }
}

fn creator(
    session: &SessionRef,
    workspace: Option<&WorkspaceId>,
    delegate: bool,
) -> ProviderStartAuthority {
    ProviderStartAuthority::Session {
        creator: session.clone(),
        workspace: workspace.cloned(),
        delegate,
    }
}

async fn submit_start(
    host: &HostConversationFixture,
    root: &Path,
    authority: ProviderStartAuthority,
) -> ConversationOperationWaitRequest {
    let request = start_request(host, root, &authority);
    let operation_id = request.operation_id.clone();
    let admitted = host
        .supervisor
        .inner
        .central_start_admission
        .get()
        .unwrap()
        .admit_fixture_start(request, authority)
        .unwrap_or_else(|error| panic!("{}", error.message()));
    host.supervisor.create_admitted(admitted).await.unwrap();
    ConversationOperationWaitRequest {
        operation_id,
        timeout_seconds: 30.try_into().unwrap(),
    }
}

fn start_request(
    host: &HostConversationFixture,
    root: &Path,
    authority: &ProviderStartAuthority,
) -> ConversationCreateRequest {
    let caller = match authority {
        ProviderStartAuthority::Operator { .. } | ProviderStartAuthority::CentralGrant { .. } => {
            serde_json::from_value::<ProviderIdentity>(
                json!({"humanId":"admitted-workspace-operator"}),
            )
            .unwrap()
        }
        ProviderStartAuthority::Session { creator, .. } => {
            ProviderIdentity::Session(creator.clone())
        }
    };
    ConversationCreateRequest {
        operation_id: OperationId::generate(),
        endpoint: host.binding.endpoint.clone(),
        generation: None,
        working_directory: root.display().to_string().try_into().unwrap(),
        created_by: caller.clone(),
        approver: caller,
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        settings: Some(ProviderRequestedSettings {
            mode: Some("plan".to_owned()),
            ..Default::default()
        }),
        work_roots: Vec::new(),
        target_machine_id: None,
    }
}

async fn start_created(
    host: &HostConversationFixture,
    root: &Path,
    authority: ProviderStartAuthority,
) -> SessionRef {
    let wait = submit_start(host, root, authority).await;
    let result = host.supervisor.wait(wait).await.unwrap();
    let ConversationOperationWaitOutput::Available {
        settlement: ConversationOperationSettlement::Created { target, .. },
    } = result.output
    else {
        panic!("expected a published provider session, got {result:?}")
    };
    target
}

#[derive(Deserialize)]
struct ProviderReceipt {
    sessions: Vec<ProviderLaunchReceipt>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProviderLaunchReceipt {
    session_id: String,
}

async fn assert_refused(
    host: &HostConversationFixture,
    root: &Path,
    central: &ObjectStorage,
    authority: ProviderStartAuthority,
    expected_message: &str,
) {
    let wait = submit_start(host, root, authority).await;
    let refusal = host.supervisor.wait(wait).await.unwrap_err();
    assert_eq!(refusal.kind, ConversationOperationFailureKind::Unavailable);
    assert_eq!(refusal.stage, ConversationOperationFailureStage::Settlement);
    assert_eq!(refusal.effect, ProviderOperationEffect::Applied);
    assert_eq!(String::from(refusal.message), expected_message);
    assert!(refusal.target.is_none());

    let receipt: ProviderReceipt =
        serde_json::from_slice(&std::fs::read(root.join("provider.json")).unwrap()).unwrap();
    let session = &receipt.sessions.last().unwrap().session_id;
    let target = SessionRef {
        endpoint: host.binding.endpoint.clone(),
        session_id: SessionId::try_from(session.clone()).unwrap(),
    };
    assert!(host.supervisor.owner_session_snapshot(&target).is_none());
    let mut store = host.store.lock().await;
    assert!(matches!(
        store.provider_registration_state(&target).await.unwrap(),
        Some(ProviderRegistrationState::Ended {
            ending: ProviderSessionEnding::Unbound,
            ..
        })
    ));
    assert!(store.session_record(&target).await.unwrap().is_none());
    drop(store);
    assert!(central.read(Statement {
        sql: "SELECT central_session_id FROM actor_machine_sessions WHERE current_agent_session_id=?",
        args: vec![SqlValue::Text(session.clone())],
    }).await.unwrap().rows.is_empty());
}

async fn assert_registered_workspace(
    host: &HostConversationFixture,
    target: &SessionRef,
    workspace: &WorkspaceId,
) -> ProviderSessionBinding {
    let registration = host
        .store
        .lock()
        .await
        .provider_registration_state(target)
        .await
        .unwrap();
    let Some(ProviderRegistrationState::Registered {
        attachment,
        binding,
    }) = registration
    else {
        panic!("expected the registered binding for {target:?}")
    };
    assert_eq!(&attachment.workspace_id, workspace);
    binding
}

async fn assert_central_workspace(
    host: &ObjectStorage,
    binding: &ProviderSessionBinding,
    workspace: &WorkspaceId,
    parent: Option<&ProviderSessionBinding>,
) {
    let row = host.read(Statement {
        sql: "SELECT s.workspace_id,s.session_state,s.session_kind,d.parent_session_id
            FROM actor_machine_sessions s LEFT JOIN actor_delegates d ON d.delegate_session_id=s.central_session_id
            WHERE s.central_session_id=?",
        args: vec![SqlValue::Text(binding.central_session_id.to_string())],
    }).await.unwrap();
    let (kind, parent) = parent.map_or(("ordinary", SqlValue::Null), |binding| {
        (
            "delegate",
            SqlValue::Text(binding.central_session_id.to_string()),
        )
    });
    assert_eq!(
        row.rows,
        vec![vec![
            SqlValue::Text(workspace.to_string()),
            SqlValue::Text("active".to_owned()),
            SqlValue::Text(kind.to_owned()),
            parent,
        ]]
    );
}

async fn seed_fixture_row(host: &ObjectStorage, sql: &'static str, values: &[&str]) {
    let batch = StatementBatch {
        statements: vec![GuardedStatement {
            statement: Statement {
                sql,
                args: values
                    .iter()
                    .map(|value| SqlValue::Text((*value).to_owned()))
                    .collect(),
            },
            expect: RowExpectation::Exactly(1),
        }],
        alarm: AlarmUpdate::Unchanged,
    };
    let outcome = host.run_batch(batch).await.unwrap();
    assert!(
        matches!(outcome, BatchOutcome::Applied { .. }),
        "{outcome:?}"
    );
}
