//! D136 and Hop 1 through the Host's real Codex creation and restart boundaries.

mod managed_codex_accounts;
mod native_fixture;
mod personal_plain_set;
mod saved_session_fork;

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
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{ProviderRegistrationState, StoredHarness};
use switchboard_ticket_authority::LocalOwnerProofAuthority;
use tokio_util::sync::CancellationToken;

use self::native_fixture::NativeFixture;
use super::stack::{
    FixtureSessionKey, central_with_ticket_key, enroll_mac, message_system_fixture,
    private_directory,
};
use crate::joined_remote_create_stack::fixture::{RegistrationHold, WireTap};

const INTERACTIVE_LEAD: &str = "019f0000-0000-7000-8000-000000006a01";
const NEVER_ADMITTED_CHAT: &str = "019f0000-0000-7000-8000-000000006a0f";
const FIRST_MANAGED_CHAT: &str = "019f0000-0000-7000-8000-000000006b01";
const SECOND_MANAGED_CHAT: &str = "019f0000-0000-7000-8000-000000006b02";
const DEPTH_TWO_MANAGED_CHAT: &str = "019f0000-0000-7000-8000-000000006b03";
const MANAGED_LEAD: &str = "019f0000-0000-7000-8000-000000006a02";
const CREATE_REFUSED: &str = "019f0000-0000-7000-8000-000000006c01";
const CREATE_FIRST: &str = "019f0000-0000-7000-8000-000000006c02";
const CREATE_SECOND: &str = "019f0000-0000-7000-8000-000000006c03";
const CREATE_DEPTH_TWO: &str = "019f0000-0000-7000-8000-000000006c05";
const CREATE_DEPTH_THREE_REFUSED: &str = "019f0000-0000-7000-8000-000000006c06";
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
        Self::start_for(None).await
    }

    async fn start_for(owner: Option<workspace_ids::PersonId>) -> Self {
        let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("fixture epoch")));
        let central = central_with_ticket_key(clock.clone()).await;
        let root = socket_root().expect("private root for Host sockets");
        let (enrolled, _) = enroll_mac(&central, root.path(), clock.clone(), owner).await;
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
        self.start_host_with(false).await
    }

    async fn start_host_with(&self, accounts: bool) -> CollaborationRuntime {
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
        let inputs = CollaborationRuntimeInputs {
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
        };
        let start = MessageSystemTestStart {
            router_root: router_root.to_owned(),
            message_system: fixture,
            local_owner_proofs: proofs.verifier(),
            tailscale: None,
            session_key_custody: Some(KeychainDataKeyCustody::with_keychain(
                router_root.join("secrets"),
                Arc::new(FixtureSessionKey),
            )),
        };
        let clock = self.clock.clone();
        let started = if accounts {
            CollaborationRuntime::start_authenticated_account_providers_fixture(
                inputs,
                Vec::new(),
                start,
                clock,
            )
            .await
        } else {
            CollaborationRuntime::runtime_test_start_with_authenticated_message_system(
                inputs,
                Vec::new(),
                start,
                clock,
            )
            .await
        };
        let mut runtime = started.expect("enrolled Host");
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

mod admission_fixture;
use admission_fixture::{admission_input, admit_lead, create_input, load, register_managed_parent};

#[tokio::test]
async fn managed_codex_launch_and_restart_preserve_admission_and_hop_one() {
    let stack = ManagedCodexStack::start().await;
    let runtime = stack.start_host().await;
    let (lead, expected_approvals) = admit_lead(&stack, &runtime).await;
    let endpoint = lead.endpoint.clone();
    let admission = runtime
        .interactive_session_admission()
        .expect("interactive admission");

    // The admitted Lead would be believed on the owner's socket without its token; a chat
    // nobody admitted is not.
    let anonymous = CollaborationAccess::api(&stack.service);
    let never_admitted = SessionRef {
        session_id: NEVER_ADMITTED_CHAT
            .to_owned()
            .try_into()
            .expect("unadmitted chat id"),
        ..lead.clone()
    };
    let unproven = ConversationClient::connect(&anonymous, &endpoint)
        .await
        .expect("Codex endpoint")
        .create(
            create_input(&never_admitted, &stack.workspace, CREATE_REFUSED),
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
        create_input(&lead, &stack.workspace, CREATE_FIRST),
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
    let created = ConversationClient::connect(&managed_access, &target.endpoint)
        .await
        .expect("delegate client")
        .create(
            create_input(&target, &stack.workspace, CREATE_DEPTH_TWO),
            CALL_BUDGET,
        )
        .await
        .expect("the first delegate may create a depth-two session");
    let ConversationCreateOutcome::Created {
        target: depth_two, ..
    } = created
    else {
        panic!("the depth-two create did not settle as created");
    };
    assert_eq!(
        String::from(depth_two.session_id.clone()),
        DEPTH_TWO_MANAGED_CHAT
    );
    stack.assert_registered(&depth_two).await;
    let depth_two_token = managed
        .read(DEPTH_TWO_MANAGED_CHAT)
        .expect("safe depth-two managed file")
        .expect("depth-two managed bearer");
    assert!(
        depth_two_token.as_str() != first_token.as_str(),
        "the depth-two session shared its parent's Hop 1 bearer"
    );
    stack
        .assert_workspace_call(DEPTH_TWO_MANAGED_CHAT, depth_two_token.as_str())
        .await;
    let depth_two_access =
        CollaborationAccess::api_with_bearer_token(&stack.service, depth_two_token);
    let denied = ConversationClient::connect(&depth_two_access, &depth_two.endpoint)
        .await
        .expect("depth-two delegate client")
        .create(
            create_input(&depth_two, &stack.workspace, CREATE_DEPTH_THREE_REFUSED),
            CALL_BUDGET,
        )
        .await;
    assert!(
        matches!(denied, Err(ConversationClientError::Client(ref source))
        if source.conversation_failure().is_some_and(|failure| failure.kind == ConversationOperationFailureKind::CreatorNotAllowed)),
        "{denied:?}"
    );

    let parent = register_managed_parent(&runtime, &target.endpoint, &stack.workspace).await;
    load(&lead_access, parent.clone(), &lead, &stack.workspace).await;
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
        3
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
            .read(DEPTH_TWO_MANAGED_CHAT)
            .expect("depth-two managed file after boot")
            .is_none()
    );
    assert!(
        managed
            .read(SECOND_MANAGED_CHAT)
            .expect("managed file after boot")
            .is_none()
    );
    load(&lead_access, target, &lead, &stack.workspace).await;
    load(&lead_access, lead.clone(), &lead, &stack.workspace).await;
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

#[tokio::test]
async fn prompt_timeout_after_managed_create_keeps_running_target() {
    let stack = ManagedCodexStack::start().await;
    stack.native.hold_turn();
    stack.registration_hold.release.cancel();
    let runtime = stack.start_host().await;
    let (lead, _) = admit_lead(&stack, &runtime).await;
    let token = InteractiveSessionTokenFiles::new(stack.enrolled.root())
        .read(INTERACTIVE_LEAD)
        .expect("interactive file")
        .expect("interactive bearer");
    let access = CollaborationAccess::api_with_bearer_token(&stack.service, token);
    let parent = register_managed_parent(&runtime, &lead.endpoint, &stack.workspace).await;
    load(&access, parent.clone(), &lead, &stack.workspace).await;
    let token = ManagedSessionTokenFiles::new(&stack.service)
        .read(MANAGED_LEAD)
        .expect("ordinary bearer file")
        .expect("ordinary bearer");
    let parent_access = CollaborationAccess::api_with_bearer_token(&stack.service, token);
    let outcome = ConversationClient::create_and_prompt(
        &parent_access,
        ConversationCreatePromptInput {
            create: create_input(&parent, &stack.workspace, CREATE_FIRST),
            prompt_operation_id: None,
            message: PublicPromptContent::Agent {
                sender: parent,
                text: "hold this turn".to_owned().try_into().expect("prompt"),
            },
            prompt_effort: None,
        },
        Duration::from_secs(1),
        CancellationToken::new(),
    )
    .await
    .expect("prompt timeout");
    let ConversationCreatePromptOutcome::Prompt {
        create_operation_id,
        prompt,
    } = outcome
    else {
        panic!("creation already settled: {outcome:?}");
    };
    assert_eq!(String::from(create_operation_id), CREATE_FIRST);
    let ConversationOperationResult::Running { target, .. } = *prompt else {
        panic!("the native turn is still running");
    };
    assert_eq!(target.endpoint, lead.endpoint);
    assert_eq!(String::from(target.session_id.clone()), FIRST_MANAGED_CHAT);
    stack.assert_registered(&target).await;
    let requests = stack.native.requests().await;
    for method in ["thread/start", "turn/start"] {
        assert_eq!(requests.iter().filter(|r| r["method"] == method).count(), 1);
    }
    runtime.shutdown().await.expect("Host shutdown");
    stack.native.close().await;
    stack.central.close().await.expect("Central shutdown");
}
