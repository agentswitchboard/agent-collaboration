//! D136 and Hop 1 through the Host's real Codex creation and restart boundaries.

mod native_fixture;

use std::{
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use central_storage::{SqlValue, Statement};
use codex_router_host::{
    BackendSchemaEvidence, CollaborationRuntime, CollaborationRuntimeInputs, McpStdioBridge,
    MessageSystemTestStart,
};
use codex_router_secret_store::data_key_custody::KeychainDataKeyCustody;
use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_central_tokio::test_support::{MachineLinkFixture, socket_root};
use collaboration_client::{
    CollaborationAccess, CollaborationClient, ConversationClient, ConversationClientError,
    ConversationCreateInput, ConversationCreatePromptInput, ConversationCreatePromptOutcome,
    ConversationLoadInput, ConversationOperationResult, PublicPromptContent,
};
use collaboration_protocol::{
    ConversationCreateOutcome, ConversationOperationFailureKind, EndpointRef, RouterAccess,
    SessionRef,
};
use interactive_session_token_file::{InteractiveSessionTokenFiles, ManagedSessionTokenFiles};
use router_clock::ManualClock;
use serde_json::json;
use switchboard_central_link::DialAddress;
use switchboard_credentials_store::CredentialsStore;
use switchboard_message_system::test_support::{EPOCH, EnrolledFixtureMac};
use switchboard_session_registration::{
    InteractiveAdmissionFailure, InteractiveAdmissionInput, InteractiveAdmissionOutcome,
    InteractiveAdmissionRefusal,
};
use switchboard_session_store::{ProviderOperationStore, ProviderRegistrationState, StoredHarness};
use switchboard_ticket_authority::LocalOwnerProofAuthority;
use tokio_util::sync::CancellationToken;

use self::native_fixture::NativeFixture;
use super::stack::{
    FixtureSessionKey, central_with_ticket_key, enroll_mac, message_system_fixture,
    private_directory,
};
use crate::joined_remote_create_stack::fixture::{RegistrationHold, WireTap};

const INTERACTIVE_LEAD: &str = "019f0000-0000-7000-8000-000000006a01";
const FIRST_MANAGED_CHAT: &str = "019f0000-0000-7000-8000-000000006b01";
const SECOND_MANAGED_CHAT: &str = "019f0000-0000-7000-8000-000000006b02";
const MANAGED_LEAD: &str = "019f0000-0000-7000-8000-000000006a02";
const CREATE_REFUSED: &str = "019f0000-0000-7000-8000-000000006c01";
const CREATE_FIRST: &str = "019f0000-0000-7000-8000-000000006c02";
const CREATE_SECOND: &str = "019f0000-0000-7000-8000-000000006c03";
const CALL_BUDGET: Duration = Duration::from_secs(15);

struct ManagedCodexStack {
    central: MachineLinkFixture,
    clock: Arc<ManualClock>,
    enrolled: Arc<EnrolledFixtureMac>,
    service: PathBuf,
    workspace: PathBuf,
    native: NativeFixture,
    wire: WireTap,
    registration_hold: Arc<RegistrationHold>,
    root: tempfile::TempDir,
}

impl ManagedCodexStack {
    async fn start() -> Self {
        let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("fixture epoch")));
        let central = central_with_ticket_key(clock.clone()).await;
        let root = socket_root().expect("private root for Host sockets");
        let (enrolled, _) = enroll_mac(&central, root.path(), clock.clone(), None).await;
        // Keep the native socket under Darwin's SUN_LEN even with a deep TMPDIR.
        let service = private_directory(&root.path().join("c"));
        let workspace = private_directory(&root.path().join("work"));
        let native = NativeFixture::start(root.path(), &workspace, &service).await;
        let registration_hold = Arc::new(RegistrationHold {
            session: FIRST_MANAGED_CHAT
                .parse()
                .expect("first managed session id"),
            reached: CancellationToken::new(),
            release: CancellationToken::new(),
        });
        let wire =
            WireTap::start_with_hold(&central.origin(), Some(registration_hold.clone())).await;
        Self {
            central,
            clock,
            enrolled: Arc::new(enrolled),
            service,
            workspace,
            native,
            wire,
            registration_hold,
            root,
        }
    }

    async fn start_host(&self) -> CollaborationRuntime {
        let router_root = self.enrolled.root();
        let export = &self.native.export;
        let fixture = message_system_fixture(
            self.enrolled.clone(),
            DialAddress::test_loopback(
                &self
                    .wire
                    .dial_url(&self.central.url(self.central.organization_id.as_str())),
            )
            .expect("tapped Central link"),
            self.clock.clone(),
        );
        let proofs = LocalOwnerProofAuthority::new(rustix::process::geteuid().as_raw())
            .expect("owner proof authority");
        let mut runtime =
            CollaborationRuntime::runtime_test_start_with_authenticated_message_system(
                CollaborationRuntimeInputs {
                    directory: self.service.clone(),
                    codex_home: router_root.join("codex"),
                    backend_socket: self.root.path().join("b.sock"),
                    mcp_bind: ([127, 0, 0, 1], 0).into(),
                    native_schema: Some(export.clone()),
                    peer_registry_directory: Some(router_root.join("peers")),
                    remote_control_server_name: None,
                    owner_human_id: None,
                    mcp_stdio_bridge: Some(McpStdioBridge {
                        executable: PathBuf::from("/bin/sh"),
                        arguments: vec!["mcp-stdio-bridge".to_owned()],
                    }),
                },
                Vec::new(),
                MessageSystemTestStart {
                    router_root: router_root.to_owned(),
                    message_system: fixture,
                    local_owner_proofs: proofs.verifier(),
                    tailscale: None,
                    session_key_custody: Some(KeychainDataKeyCustody::with_keychain(
                        router_root.join("secrets"),
                        Arc::new(FixtureSessionKey),
                    )),
                },
                self.clock.clone(),
            )
            .await
            .expect("enrolled Host");
        runtime
            .backend_ready(
                EPOCH.to_owned().try_into().expect("backend timestamp"),
                Some(BackendSchemaEvidence {
                    running_executable: export.executable(),
                    export,
                }),
            )
            .await
            .expect("advertised Codex generation");
        assert!(runtime.provider_supervisor_for_test().is_none());
        runtime
    }

    async fn approval_ids(&self) -> Vec<Vec<SqlValue>> {
        self.central
            .host
            .central(&self.central.organization_id)
            .await
            .expect("Central workspace")
            .runtime()
            .statement_host()
            .read(Statement {
                sql: "SELECT approval_id FROM durable_action_approvals ORDER BY approval_id",
                args: Vec::new(),
            })
            .await
            .expect("Central approval rows")
            .rows
    }

    async fn registration(&self, session: &SessionRef) -> Option<ProviderRegistrationState> {
        let mut store =
            ProviderOperationStore::open(&self.service.join("provider-operations.sqlite"))
                .await
                .expect("managed provider store");
        store
            .provider_registration_state(session)
            .await
            .expect("managed registration state")
    }

    async fn assert_registered(&self, session: &SessionRef) {
        let Some(ProviderRegistrationState::Registered {
            attachment,
            binding,
        }) = self.registration(session).await
        else {
            panic!("the Codex session was not registered");
        };
        assert_eq!(attachment.workspace_id.as_str(), SESSION_WORKSPACE);
        let mut credential_store = CredentialsStore::open_in_directory_with_clock(
            self.enrolled.root(),
            self.clock.as_ref(),
        )
        .await
        .expect("session credentials store");
        let agent_session_id = String::from(session.session_id.clone())
            .parse()
            .expect("agent session id");
        let credential = credential_store
            .lookup_session_credential_by_agent_session_id(&agent_session_id)
            .await
            .expect("sealed credential read")
            .expect("saved Central credential");
        assert_eq!(credential.central_session_id, binding.central_session_id);
        assert_eq!(credential.agent_program.as_str(), "codex");
    }

    async fn assert_workspace_call(&self, caller: &str, token: &str) {
        let client = CollaborationClient::connect_fixture(
            &self.service,
            "managed-codex",
            self.clock.clone(),
        )
        .await
        .expect("MCP client")
        .with_fixture_bearer_token(token.to_owned());
        let workspaces = client
            .workspace_list(
                serde_json::from_value(json!({
                    "callerSessionId": caller,
                    "includeArchived": false,
                    "cursor": {"order": "oldestFirst", "position": null},
                    "limit": 20,
                }))
                .expect("workspace list arguments"),
            )
            .await
            .expect("workspace list reply");
        assert!(workspaces.result.succeeded(), "{workspaces:?}");
        let listed = serde_json::to_string(&workspaces).expect("workspace list result");
        assert!(listed.contains(r#""state":"answered""#), "{listed}");
        assert!(listed.contains(SESSION_WORKSPACE), "{listed}");
    }
}

fn admission_input(id: &str) -> InteractiveAdmissionInput {
    InteractiveAdmissionInput {
        session_id: id.to_owned(),
        workspace_id: SESSION_WORKSPACE.to_owned(),
        harness: Some("codex".to_owned()),
        approval_id: None,
    }
}

fn create_input(
    creator: &SessionRef,
    working_directory: &Path,
    operation: &str,
) -> ConversationCreateInput {
    ConversationCreateInput {
        operation_id: operation.to_owned().try_into().expect("create operation"),
        endpoint: creator.endpoint.clone(),
        working_directory: working_directory.to_owned(),
        access: RouterAccess::WorkspaceWrite,
        created_by: creator.clone().into(),
        approver: None,
        generation: None,
        model: Some("gpt-5.6-sol".to_owned()),
        mode: None,
        effort: Some("medium".to_owned()),
        fast: None,
        fork: None,
        root_message_id: None,
        work_roots: Vec::new(),
        full_access_approval_id: None,
    }
}

async fn load(
    access: &CollaborationAccess,
    target: SessionRef,
    caller: &SessionRef,
    workspace: &Path,
) {
    let resumed = ConversationClient::connect(access, &target.endpoint)
        .await
        .expect("advertised Codex ACP channel")
        .load(
            ConversationLoadInput {
                operation_id: None,
                target: target.clone(),
                working_directory: workspace.to_owned(),
                requested_by: caller.clone().into(),
                approver: None,
                access: RouterAccess::WorkspaceWrite,
                generation: None,
            },
            CALL_BUDGET,
        )
        .await
        .expect("Codex ACP load");
    assert!(
        matches!(resumed, ConversationOperationResult::Completed { target: loaded, .. } if loaded == target)
    );
}

/// Central allows only ordinary sessions to create delegates. Register an ordinary
/// managed parent through the same eligibility and registration RPCs as an operator.
async fn register_managed_parent(
    runtime: &CollaborationRuntime,
    endpoint: &EndpointRef,
    workspace: &Path,
) -> SessionRef {
    use collaboration_protocol::{
        ConversationCreateRequest, ProviderIdentity, ProviderRequestedPolicy,
    };
    use switchboard_session_registration::{OperatorWorkspaceSelection, ProviderStartAuthority};
    use switchboard_session_store::ProviderSessionRecord;

    let target = SessionRef {
        endpoint: endpoint.clone(),
        session_id: MANAGED_LEAD
            .to_owned()
            .try_into()
            .expect("ordinary managed id"),
    };
    let registrar = runtime.registration_for_test().expect("Host registrar");
    let owner = ProviderIdentity::Human {
        human_id: "fixture-owner".to_owned().try_into().expect("owner"),
    };
    let request = ConversationCreateRequest {
        operation_id: "019f0000-0000-7000-8000-000000006c04"
            .to_owned()
            .try_into()
            .expect("operator create id"),
        endpoint: endpoint.clone(),
        generation: None,
        working_directory: workspace
            .display()
            .to_string()
            .try_into()
            .expect("workspace directory"),
        created_by: owner.clone(),
        approver: owner,
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WorkspaceWrite,
        },
        settings: None,
        work_roots: vec![],
        target_machine_id: None,
        full_access_approval_id: None,
    };
    let admitted = registrar
        .admit_fixture_start(
            request,
            ProviderStartAuthority::Operator {
                workspace: OperatorWorkspaceSelection::Named(
                    SESSION_WORKSPACE.parse().expect("workspace"),
                ),
            },
        )
        .expect("operator admission");
    let (request, prepared) = registrar
        .prepare_start(admitted)
        .await
        .expect("ordinary start eligibility");
    prepared
        .with_record(move |target, updated_at_ms| ProviderSessionRecord {
            target,
            working_directory: request.working_directory,
            requested_policy: request.requested_policy,
            created_by: request.created_by,
            approver: request.approver,
            updated_at_ms,
            resume: Default::default(),
            antigravity_account_id: None,
        })
        .register_opening(target.clone(), &CancellationToken::new())
        .await
        .expect("ordinary parent registered");
    target
}

#[tokio::test]
async fn managed_codex_launch_and_restart_preserve_admission_and_hop_one() {
    let stack = ManagedCodexStack::start().await;
    let runtime = stack.start_host().await;
    let endpoint = EndpointRef {
        service_id: runtime.service_id().clone(),
        endpoint_id: "codex-local".to_owned().try_into().expect("Codex endpoint"),
    };
    let admission = runtime
        .interactive_session_admission()
        .expect("interactive admission");
    let InteractiveAdmissionOutcome::PendingApproval(approval) = admission
        .admit(admission_input(INTERACTIVE_LEAD))
        .await
        .expect("interactive approval raised")
    else {
        panic!("a directly opened chat did not ask for owner approval");
    };
    stack
        .central
        .approve_session_as_owner(approval.approval_id.as_str())
        .await
        .expect("owner approves the interactive Lead");
    let InteractiveAdmissionOutcome::Admitted(lead) = admission
        .admit(InteractiveAdmissionInput {
            approval_id: Some(approval.approval_id.as_str().to_owned()),
            ..admission_input(INTERACTIVE_LEAD)
        })
        .await
        .expect("interactive Lead admitted")
    else {
        panic!("approved Lead was not admitted");
    };
    assert_eq!(lead.session.endpoint, endpoint);
    let expected_approvals = vec![vec![SqlValue::Text(
        approval.approval_id.as_str().to_owned(),
    )]];
    assert_eq!(stack.approval_ids().await, expected_approvals);

    let anonymous = CollaborationAccess::api(&stack.service);
    let unproven = ConversationClient::connect(&anonymous, &endpoint)
        .await
        .expect("Codex endpoint")
        .create(
            create_input(&lead.session, &stack.workspace, CREATE_REFUSED),
            CALL_BUDGET,
        )
        .await;
    assert!(
        matches!(unproven, Err(ConversationClientError::Client(ref source))
        if source.conversation_failure().is_some_and(|failure|
            failure.kind == ConversationOperationFailureKind::AuthenticationRequired)),
        "{unproven:?}"
    );
    assert!(
        stack.native.requests().await.is_empty(),
        "unproven create crossed the native socket"
    );

    let interactive = InteractiveSessionTokenFiles::new(stack.enrolled.root());
    let lead_token = interactive
        .read(INTERACTIVE_LEAD)
        .expect("Lead bearer file")
        .expect("Lead bearer");
    let lead_access =
        CollaborationAccess::api_with_bearer_token(&stack.service, lead_token.clone());
    let managed = ManagedSessionTokenFiles::new(&stack.service);
    let create = ConversationClient::connect(&lead_access, &endpoint)
        .await
        .expect("Codex endpoint");
    let create = create.create(
        create_input(&lead.session, &stack.workspace, CREATE_FIRST),
        CALL_BUDGET,
    );
    let release_registration = stack.registration_hold.release.clone().drop_guard();
    tokio::pin!(create);
    tokio::select! {
        () = stack.registration_hold.reached.cancelled() => {}
        outcome = &mut create => panic!("the create settled before registration: {outcome:?}"),
    }
    let launched = SessionRef {
        endpoint,
        session_id: FIRST_MANAGED_CHAT
            .to_owned()
            .try_into()
            .expect("launched Codex id"),
    };
    assert!(matches!(stack.registration(&launched).await,
        Some(ProviderRegistrationState::Launched { launch, .. })
            if launch.agent_program == StoredHarness::Codex));
    assert!(
        managed
            .read(FIRST_MANAGED_CHAT)
            .expect("managed file while registration is held")
            .is_none()
    );
    drop(release_registration);
    let created = create
        .await
        .expect("managed Codex create from interactive Lead");
    let ConversationCreateOutcome::Created { target, .. } = created else {
        panic!("Codex create did not settle as created");
    };
    assert_eq!(target, launched);
    stack.assert_registered(&target).await;
    assert!(matches!(
        admission.admit(admission_input(FIRST_MANAGED_CHAT)).await,
        Err(InteractiveAdmissionRefusal::Admission(
            InteractiveAdmissionFailure::ManagedSession
        ))
    ));
    assert!(
        interactive
            .read(FIRST_MANAGED_CHAT)
            .expect("interactive token check")
            .is_none()
    );

    let first_token = managed
        .read(FIRST_MANAGED_CHAT)
        .expect("safe managed file")
        .expect("managed bearer");
    assert_eq!(
        managed
            .path_for(FIRST_MANAGED_CHAT)
            .metadata()
            .expect("token mode")
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    stack
        .assert_workspace_call(FIRST_MANAGED_CHAT, first_token.as_str())
        .await;
    let managed_access =
        CollaborationAccess::api_with_bearer_token(&stack.service, first_token.clone());
    let denied = ConversationClient::connect(&managed_access, &target.endpoint)
        .await
        .expect("delegate client")
        .create(
            create_input(
                &target,
                &stack.workspace,
                "019f0000-0000-7000-8000-000000006c05",
            ),
            CALL_BUDGET,
        )
        .await;
    assert!(
        matches!(denied, Err(ConversationClientError::Client(ref source))
        if source.conversation_failure().is_some_and(|failure| failure.kind == ConversationOperationFailureKind::CreatorNotAllowed)),
        "{denied:?}"
    );

    let parent = register_managed_parent(&runtime, &target.endpoint, &stack.workspace).await;
    load(
        &lead_access,
        parent.clone(),
        &lead.session,
        &stack.workspace,
    )
    .await;
    let parent_token = managed
        .read(MANAGED_LEAD)
        .expect("ordinary bearer file")
        .expect("ordinary bearer");
    let parent_access = CollaborationAccess::api_with_bearer_token(&stack.service, parent_token);
    let created_and_prompted = ConversationClient::create_and_prompt(
        &parent_access,
        ConversationCreatePromptInput {
            create: create_input(&parent, &stack.workspace, CREATE_SECOND),
            prompt_operation_id: None,
            message: PublicPromptContent::Agent {
                sender: parent,
                text: "prompt after registration"
                    .to_owned()
                    .try_into()
                    .expect("prompt text"),
            },
            prompt_effort: None,
        },
        CALL_BUDGET,
        CancellationToken::new(),
    )
    .await
    .expect("managed Codex create and prompt from an ordinary managed session");
    let ConversationCreatePromptOutcome::Prompt { prompt, .. } = created_and_prompted else {
        panic!("managed create-and-prompt did not dispatch its prompt");
    };
    let ConversationOperationResult::Completed { target: second, .. } = *prompt else {
        panic!("managed prompt did not settle");
    };
    assert_eq!(String::from(second.session_id.clone()), SECOND_MANAGED_CHAT);
    stack.assert_registered(&second).await;
    let second_token = managed
        .read(SECOND_MANAGED_CHAT)
        .expect("safe managed file")
        .expect("second bearer");
    assert!(
        second_token.as_str() != first_token.as_str(),
        "sessions shared a Hop 1 bearer"
    );
    assert_eq!(stack.approval_ids().await, expected_approvals);
    let requests = stack.native.requests().await;
    assert_eq!(
        requests
            .iter()
            .filter(|frame| frame["method"] == "thread/start")
            .count(),
        2
    );
    assert_eq!(
        requests
            .iter()
            .filter(|frame| frame["method"] == "turn/start")
            .count(),
        1
    );

    drop(admission);
    runtime.shutdown().await.expect("first Host shutdown");
    let restarted = stack.start_host().await;
    assert!(
        managed
            .read(FIRST_MANAGED_CHAT)
            .expect("managed file after boot")
            .is_none()
    );
    assert!(
        managed
            .read(SECOND_MANAGED_CHAT)
            .expect("managed file after boot")
            .is_none()
    );
    load(&lead_access, target, &lead.session, &stack.workspace).await;
    load(
        &lead_access,
        lead.session.clone(),
        &lead.session,
        &stack.workspace,
    )
    .await;
    let renewed = managed
        .read(FIRST_MANAGED_CHAT)
        .expect("safe restored file")
        .expect("restored managed bearer");
    assert!(
        renewed.as_str() != first_token.as_str(),
        "restored session retained its old bearer"
    );
    assert!(
        managed
            .read(INTERACTIVE_LEAD)
            .expect("managed file check for interactive Lead")
            .is_none()
    );
    assert!(
        interactive
            .read(INTERACTIVE_LEAD)
            .expect("interactive bearer after restart")
            .is_some_and(|token| token.as_str() == lead_token.as_str()),
        "load changed the interactive Lead's bearer"
    );
    stack
        .assert_workspace_call(FIRST_MANAGED_CHAT, renewed.as_str())
        .await;
    assert_eq!(stack.approval_ids().await, expected_approvals);
    restarted.shutdown().await.expect("restarted Host shutdown");
    stack.native.close().await;
    stack.central.close().await.expect("Central shutdown");
}
