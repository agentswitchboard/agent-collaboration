//! Close and Reopen through Central on an enrolled Mac with accounts on: the session gives its
//! place back, nothing but the reopen lets it in again, and it opens where it was.
use super::*;
use crate::provider_conversation_submission::{submit_provider_load, submit_provider_prompt};
use collaboration_client::CollaborationClient;
use collaboration_protocol::{
    ConversationCloseRequest, ConversationLoadRequest, ConversationPromptRequest,
    ConversationReopenRequest, MessageContent, MessageDelivery, OperationId,
    ProviderRequestedPolicy, RouterAccess,
};
use std::{fs, os::unix::fs::PermissionsExt};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    CreditUsagePolicy, HarnessAuthMethod, PrincipalSlotId, ProfileAdminStatus,
};
use switchboard_account_store::{AccountStore, HARNESS_ACCOUNTS_DATABASE};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{SessionCommandRefusal, SessionDesiredState};

struct Accounts {
    harness: AccountHarnessKind,
    stack: V10Stack,
    client: Option<CollaborationClient>,
}

fn account_id() -> AccountProfileId {
    AccountProfileId::new_v7(1, [7; 10])
}

impl Accounts {
    async fn new(harness: AccountHarnessKind) -> Self {
        let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("clock")));
        let central = central_with_ticket_key(clock.clone()).await;
        let root = tempfile::Builder::new()
            .prefix("reo-")
            .tempdir_in("/tmp")
            .expect("short root");
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).expect("private root");
        let owner = Some(OWNER.parse().expect("owner"));
        let (enrolled, machine) = enroll_mac(&central, root.path(), clock.clone(), owner).await;
        let stack = V10Stack::prepare(
            Exposure::LoopbackOnly,
            StackSessions::Saved,
            clock,
            central,
            root,
            enrolled,
            machine,
        )
        .await;
        Self {
            harness,
            stack,
            client: None,
        }
    }

    /// A create on the endpoint of this Host's harness, as the operator makes it.
    async fn create(&self, operation: &str) -> SessionRef {
        super::super::live_session::create_on(
            self.harness.canonical_endpoint_id(),
            &self.stack.supervisor(),
            &self.stack.session,
            self.stack.work_directory(),
            self.stack.owner(),
            operation,
            None,
        )
        .await
    }

    /// The Claude program of the older-session journeys, and the sign-in it is asked for. A
    /// new sign-in is the person of the file `person`, and notes whether a worker ran then.
    fn launch(&self) -> (codex_router_host::ExternalProviderStartup, PathBuf) {
        let root = &self.stack.router_root;
        let claude = root.join("claude");
        fs::write(
            &claude,
            include_str!("claude-sign-in-program.sh")
                .replace("@ROOT@", &root.display().to_string()),
        )
        .expect("status fixture");
        fs::set_permissions(&claude, fs::Permissions::from_mode(0o700)).expect("private program");
        let program = root.join("history-agent.ts");
        let plan = r#"{ value: "plan", name: "Plan" }"#;
        let source = include_str!("../harness_accounts/older-session-agent.ts");
        assert!(source.contains(plan));
        // The operator's create asks for the mode `auto`.
        let source = source.replace(
            plan,
            &format!(r#"{plan}, {{ value: "auto", name: "Auto" }}"#),
        );
        fs::write(&program, source).expect("ACP fixture");
        if self.harness == AccountHarnessKind::Antigravity {
            // The adapter gives the program its whole command line.
            let agy = root.join("agy");
            let node = node_test_fixture::node_executable().expect("node");
            fs::write(
                &agy,
                format!(
                    "#!/bin/sh\nif [ \"$1\" = login ]; then echo 'Signed in as synthetic-user (Google OAuth)'; exit; fi\nif [ \"$1\" = usage ]; then echo '{}'; exit; fi\nexec '{}' '{}' \"$@\"\n",
                    r#"{"groups":[{"buckets":[{"id":"gemini-weekly","window":"weekly","remaining_fraction":1}]}]}"#,
                    node.display(),
                    program.display()
                ),
            )
            .expect("Antigravity program");
            fs::set_permissions(&agy, fs::Permissions::from_mode(0o700)).expect("private program");
            let binding =
                codex_router_host::ExternalProviderLaunchBinding::antigravity(agy.clone(), vec![])
                    .expect("Antigravity binding");
            return (
                codex_router_host::ExternalProviderStartup::Launch(binding),
                agy,
            );
        }
        let mut binding = codex_router_host::ExternalProviderLaunchBinding::claude(
            node_test_fixture::node_executable().expect("node"),
            vec![program.display().to_string()],
        )
        .expect("Claude binding");
        binding.launch.environment.extend(
            [
                ("PATH", format!("{}:/usr/bin:/bin", root.display())),
                ("HOME", root.display().to_string()),
                ("ANTHROPIC_BASE_URL", "http://127.0.0.1:9/anthropic".into()),
                ("ANTHROPIC_AUTH_TOKEN", "proxy-canary".into()),
            ]
            .map(|(name, value)| (name.to_owned(), value)),
        );
        (
            codex_router_host::ExternalProviderStartup::Launch(binding),
            claude,
        )
    }

    async fn start(&mut self, accounts: bool) {
        let (launch, cli) = self.launch();
        let (ticket_ready, ready) = watch::channel(false);
        self.stack.ticket_ready = ready;
        let stack = &mut self.stack;
        let fixture = observed_message_system_fixture(
            stack.enrolled.clone(),
            stack.link.clone(),
            stack.clock.clone(),
            ticket_ready,
        );
        if accounts {
            save_account(&stack.router_root, self.harness).await;
            let unused = stack.router_root.join("unused");
            let fixture = if self.harness == AccountHarnessKind::Antigravity {
                fixture.with_account_executables(unused, cli)
            } else {
                fixture.with_account_executables(cli, unused)
            };
            let runtime = CollaborationRuntime::start_authenticated_account_providers_fixture(
                CollaborationRuntimeInputs {
                    mcp_stdio_bridge: None,
                    directory: stack.collaboration.clone(),
                    codex_home: stack.router_root.join("codex"),
                    backend_socket: stack.router_root.join("b.sock"),
                    mcp_bind: stack.mcp_bind,
                    native_schema: None,
                    peer_registry_directory: Some(stack.router_root.join("peers")),
                    remote_control_server_name: None,
                    owner_human_id: Some(stack.owner_human.clone()),
                },
                vec![launch],
                MessageSystemTestStart {
                    router_root: stack.router_root.clone(),
                    message_system: fixture,
                    local_owner_proofs: stack.proofs.verifier(),
                    tailscale: None,
                    session_key_custody: Some(stack.session_key_custody.clone()),
                },
                stack.clock.clone(),
            )
            .await
            .expect("account Host");
            stack.runtime = Some(runtime);
        } else {
            let clock = stack.clock.clone();
            stack.start_configured(fixture, vec![launch], clock).await;
        }
        stack.wait_for_ticket_feed().await;
        self.client = Some(
            CollaborationClient::connect_fixture(
                &stack.collaboration,
                "account-reopen",
                stack.clock.clone(),
            )
            .await
            .expect("client"),
        );
    }

    async fn stop(&mut self) {
        self.client = None;
        self.stack.stop().await;
    }

    fn client(&self) -> &CollaborationClient {
        self.client.as_ref().expect("started")
    }

    async fn load(&self, target: &SessionRef) -> Result<(), String> {
        submit_provider_load(
            self.client(),
            ConversationLoadRequest {
                operation_id: OperationId::generate(),
                target: target.clone(),
                generation: None,
                working_directory: self
                    .stack
                    .router_root
                    .display()
                    .to_string()
                    .try_into()
                    .expect("directory"),
                requested_by: self.stack.owner(),
                approver: self.stack.owner(),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },
            },
        )
        .await
        .map(drop)
        .map_err(|error| format!("{error:?}"))
    }

    async fn prompt(&self, target: &SessionRef) -> Result<(), String> {
        submit_provider_prompt(
            self.client(),
            ConversationPromptRequest {
                operation_id: OperationId::generate(),
                target: target.clone(),
                generation: None,
                requested_by: self.stack.owner(),
                approver: self.stack.owner(),
                prompt: MessageContent::HumanUser {
                    text: "go".to_owned().try_into().expect("text"),
                },
                delivery: MessageDelivery::Queue,
                input_id: None,
            },
        )
        .await
        .map(drop)
        .map_err(|error| format!("{error:?}"))
    }

    async fn close(&self, target: &SessionRef) {
        self.client()
            .close_provider_conversation(ConversationCloseRequest {
                operation_id: OperationId::generate(),
                target: target.clone(),
                generation: None,
                requested_by: self.stack.owner(),
                approver: self.stack.owner(),
            })
            .await
            .expect("close submitted");
        // The close is saved at Central first. Then the session leaves its worker.
        let supervisor = self.stack.supervisor();
        while !matches!(
            self.row(target).await,
            (SessionDesiredState::Closed { .. }, _)
        ) || supervisor.live_binding(target).is_some()
        {
            tokio::task::yield_now().await;
        }
    }

    async fn reopen(&self, target: &SessionRef) {
        self.client()
            .reopen_provider_conversation(ConversationReopenRequest {
                operation_id: OperationId::generate(),
                target: target.clone(),
                generation: None,
                requested_by: self.stack.owner(),
                approver: self.stack.owner(),
            })
            .await
            .expect("reopened without a running program");
        assert_eq!(self.row(target).await.0, SessionDesiredState::Open);
    }

    /// The saved state, and the account that the row names.
    async fn row(&self, target: &SessionRef) -> (SessionDesiredState, Option<uuid::Uuid>) {
        let path = self.stack.collaboration.join("provider-operations.sqlite");
        let mut store = ProviderOperationStore::open(&path).await.expect("store");
        let row = store
            .session_record(target)
            .await
            .expect("read")
            .expect("saved session");
        store.close().await.expect("close reader");
        (
            row.desired_state,
            row.account_profile_id.map(|id| id.as_uuid()),
        )
    }

    /// How many programs were started, and whether the last one belongs to an account.
    fn programs(&self) -> (usize, bool) {
        let text = fs::read_to_string(self.stack.router_root.join("launches")).expect("launches");
        let last: serde_json::Value =
            serde_json::from_str(text.lines().last().expect("a program")).expect("record");
        (text.lines().count(), last["managed"] == true)
    }

    fn load_on_account(&self) -> u32 {
        let runtime = self.stack.runtime.as_ref().expect("started");
        let accounts = runtime.harness_accounts().expect("accounts");
        accounts
            .controller()
            .load_snapshot_for(account_id())
            .expect("load")
            .active_sessions
    }

    /// Load and prompt through the client, and the door that deliveries, schedules and compact
    /// take without a load operation. None of them starts a program or counts on the account.
    async fn closed_everywhere(&self, target: &SessionRef) {
        let before = (self.programs(), self.load_on_account());
        let reason = SessionCommandRefusal::Closed.to_string();
        for answer in [self.load(target).await, self.prompt(target).await] {
            let refusal = answer.expect_err("closed");
            assert!(refusal.contains(&reason), "{refusal}");
        }
        let supervisor = self.stack.supervisor();
        let Err(refusal) = supervisor
            .fence_load(target, &OperationId::generate())
            .await
        else {
            panic!("a delivery loaded a closed session")
        };
        assert_eq!(String::from(refusal.message), reason);
        assert_eq!((self.programs(), self.load_on_account()), before);
    }
}

async fn save_account(root: &Path, harness: AccountHarnessKind) {
    let store = AccountStore::open(&root.join(HARNESS_ACCOUNTS_DATABASE))
        .await
        .expect("account store");
    store
        .save_profile(&AccountProfile {
            profile_id: account_id(),
            label: "reopen".to_owned().try_into().expect("label"),
            harness,
            owner_person_id: OWNER.parse().expect("owner"),
            auth_method: HarnessAuthMethod::OAuth,
            local_principal_digest: None,
            principal_slot_id: Some(PrincipalSlotId::new_v7(1, [3; 10])),
            admin_status: ProfileAdminStatus::Enabled,
            credit_usage_policy: CreditUsagePolicy::Disallow,
            weekly_quota_floor_bps: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .expect("profile");
    store.close().await.expect("close store");
}

async fn an_account_session_closes_and_opens_again(harness: AccountHarnessKind) {
    let mut host = Accounts::new(harness).await;
    host.start(true).await;
    let target = host.create("019f0000-0000-7000-8000-00000000df11").await;
    host.prompt(&target).await.expect("a turn to load again");
    let account = Some(account_id().as_uuid());
    assert_eq!(
        host.row(&target).await,
        (SessionDesiredState::Open, account)
    );
    assert_eq!((host.load_on_account(), host.programs()), (1, (2, true)));

    host.close(&target).await;
    assert_eq!(host.load_on_account(), 0);
    assert_eq!(host.row(&target).await.1, account);
    host.closed_everywhere(&target).await;

    host.reopen(&target).await;
    // Open again is not loaded: it counts from its load on.
    assert_eq!((host.load_on_account(), host.programs()), (0, (2, true)));
    host.load(&target).await.expect("loads again");
    assert_eq!((host.load_on_account(), host.programs()), (1, (2, true)));
    assert_eq!(
        host.row(&target).await,
        (SessionDesiredState::Open, account)
    );
    host.prompt(&target).await.expect("works again");
    host.stop().await;
    host.stack.central.close().await.expect("stop Central");
}

#[tokio::test]
async fn a_claude_session_closes_and_opens_again_on_its_own_account() {
    an_account_session_closes_and_opens_again(AccountHarnessKind::Claude).await;
}
#[tokio::test]
async fn an_antigravity_session_closes_and_opens_again_on_its_own_account() {
    an_account_session_closes_and_opens_again(AccountHarnessKind::Antigravity).await;
}

#[tokio::test]
async fn an_older_session_closes_and_opens_again_in_its_old_home() {
    let mut host = Accounts::new(AccountHarnessKind::Claude).await;
    host.start(false).await;
    let target = host.create("019f0000-0000-7000-8000-00000000df12").await;
    host.prompt(&target).await.expect("a turn to load again");
    host.stop().await;

    host.start(true).await;
    assert_eq!((host.load_on_account(), host.programs()), (0, (2, true)));
    // Closed while no program runs for it, then once more while one does.
    for programs in [3, 3] {
        host.close(&target).await;
        host.closed_everywhere(&target).await;
        host.reopen(&target).await;
        host.load(&target).await.expect("loads again");
        assert_eq!(host.programs(), (programs, false));
        assert_eq!(host.load_on_account(), 0);
        assert_eq!(host.row(&target).await, (SessionDesiredState::Open, None));
        host.prompt(&target).await.expect("works again");
    }
    host.stop().await;
    host.stack.central.close().await.expect("stop Central");
}

#[path = "harness_accounts_sign_in_again.rs"]
mod sign_in_again;
