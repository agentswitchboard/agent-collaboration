//! A new Codex session with accounts on. It is created on its account's own server, its row
//! names that account from the first moment, and later work goes to the same server. The
//! owner's shared server hears of none of it.
use super::*;
use codex_account_adapter::CodexHomeManager;
use codex_stand_in_test_support::{Event, StandInCodex, StandInServer, drive};
use collaboration_central_conformance::signin_fixtures::OWNER;
use collaboration_client::NativeObservation;
use std::os::unix::fs::OpenOptionsExt as _;
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort as _,
    CreditUsagePolicy, HarnessAuthMethod, PrincipalSlotId, ProfileAdminStatus,
};
use switchboard_account_store::{AccountStore, HARNESS_ACCOUNTS_DATABASE};

#[cfg(test)]
#[expect(
    dead_code,
    reason = "the Host's own unit tests use the rest of the stand-in"
)]
#[path = "../../../../src/codex_stand_in_test_support.rs"]
mod codex_stand_in_test_support;

/// How often a server's start looks whether it answers.
const LOOK: Duration = Duration::from_millis(50);

struct Journey {
    stack: ManagedCodexStack,
    codex: StandInCodex,
    account: AccountProfileId,
}

impl Journey {
    /// An enrolled Mac whose owner has one signed-in Codex account.
    async fn new() -> Self {
        let stack = ManagedCodexStack::start_for(Some(OWNER.parse().expect("owner"))).await;
        let root = stack.enrolled.root().to_owned();
        let codex = StandInCodex::install(&root.join("codex"), &stack.root.path().join("k.sock"));
        let account = AccountProfile {
            profile_id: AccountProfileId::new_v7(1, [7; 10]),
            label: "managed".to_owned().try_into().expect("label"),
            harness: AccountHarnessKind::Codex,
            owner_person_id: OWNER.parse().expect("owner"),
            auth_method: HarnessAuthMethod::OAuth,
            local_principal_digest: None,
            principal_slot_id: Some(PrincipalSlotId::new_v7(1, [3; 10])),
            admin_status: ProfileAdminStatus::Enabled,
            credit_usage_policy: CreditUsagePolicy::Disallow,
            weekly_quota_floor_bps: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        let accounts = AccountStore::open(&root.join(HARNESS_ACCOUNTS_DATABASE))
            .await
            .expect("account store");
        accounts.save_profile(&account).await.expect("account");
        accounts.close().await.expect("close store");
        let homes =
            CodexHomeManager::for_router_root(&root, root.join("codex")).expect("Codex homes");
        let home = homes.prepare_profile_home(&account).expect("its folder");
        std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(home.root_dir.join("auth.json"))
            .expect("signed in");
        Self {
            account: account.profile_id,
            stack,
            codex,
        }
    }

    async fn start_host(&self) -> CollaborationRuntime {
        self.stack
            .start_enrolled(
                &self.stack.enrolled,
                &self.stack.native,
                &self.stack.service,
                self.stack.root.path(),
                &self.stack.wire,
                enrolled_host::HostPrograms {
                    accounts: true,
                    bridge: Some(enrolled_host::fixture_bridge()),
                    providers: Vec::new(),
                },
            )
            .await
    }

    /// The account's server starts, and `work` that waits for it goes on.
    async fn with_new_server<T>(&self, work: impl Future<Output = T>) -> (T, StandInServer) {
        let clock = &self.stack.clock;
        tokio::pin!(work);
        let mut server = tokio::select! {
            _ = &mut work => panic!("the work did not wait for a server"),
            server = self.codex.next_server() => server,
        };
        assert!(
            server
                .started
                .codex_home
                .ends_with(String::from(self.account))
        );
        server.next_thread(FIRST_MANAGED_CHAT).await;
        server.listen().await;
        (drive(clock, LOOK, work).await, server)
    }

    /// The account that the session's row names.
    async fn stored_account(&self, session: &SessionRef) -> Option<uuid::Uuid> {
        let path = self.stack.service.join("provider-operations.sqlite");
        let mut store = ProviderOperationStore::open(&path).await.expect("store");
        let account = store.account_profile_pin(session).await.expect("read");
        store.close().await.expect("close reader");
        account
    }

    async fn shared_server_heard_of(&self, session: &str) -> bool {
        let requests = self.stack.native.requests().await;
        requests.iter().any(|request| {
            request["method"] == "thread/start" || request.to_string().contains(session)
        })
    }

    async fn close(self) {
        self.stack.native.close().await;
        self.stack.central.close().await.expect("Central shutdown");
    }
}

/// The thread has the Router's own set and runs it without a question. The plain set of the
/// account's configuration, which chats begun in the terminal use, is off for this thread.
fn assert_one_set(asked: &serde_json::Value, configured: &std::path::Path) {
    let configured: toml::Table = std::fs::read_to_string(configured)
        .expect("the account's configuration")
        .parse()
        .expect("TOML");
    let plain = configured["mcp_servers"].as_table().expect("servers");
    assert_eq!(plain.len(), 3);
    let given = asked
        .pointer("/config/mcp_servers")
        .and_then(serde_json::Value::as_object)
        .expect("tools");
    // With accounts on, the workspace's shared connectors are the seventh.
    assert_eq!(given.len(), 7);
    for tools in ["session", "coordination", "workspace"] {
        let configured = &plain[&format!("agent-router-{tools}")];
        assert_eq!(
            configured["default_tools_approval_mode"].as_str(),
            Some("approve")
        );
        let url = configured["url"].as_str().expect("an address");
        assert!(url.ends_with(&format!("/mcp/{tools}")), "{url}");
        assert_eq!(
            given[&format!("agent-router-{tools}")],
            json!({"url": url, "enabled": false})
        );
        let own = &given[&format!("router-{tools}")];
        assert_eq!(own["default_tools_approval_mode"], "approve");
        assert!(own["command"].is_string() && own.get("enabled").is_none());
        assert!(own["args"].to_string().contains(url), "the same Router");
    }
    // Other people's tools stay asked for.
    let connectors = &given["agent-router-connectors"];
    assert!(connectors.get("default_tools_approval_mode").is_none());
}

fn lead_access(stack: &ManagedCodexStack) -> CollaborationAccess {
    let token = InteractiveSessionTokenFiles::new(stack.enrolled.root())
        .read(INTERACTIVE_LEAD)
        .expect("Lead bearer file")
        .expect("Lead bearer");
    CollaborationAccess::api_with_bearer_token(&stack.service, token)
}

/// The Host stops while Central still registers the session. Its row already names its
/// account, so after the restart it is found on that account's server.
#[tokio::test]
async fn a_new_session_belongs_to_its_account_from_its_first_row_and_after_a_restart() {
    let journey = Journey::new().await;
    let stack = &journey.stack;
    let runtime = journey.start_host().await;
    let (lead, _) = admit_lead(stack, &runtime).await;
    let access = lead_access(stack);
    let client = ConversationClient::connect(&access, &lead.endpoint)
        .await
        .expect("Codex endpoint");
    let launched = SessionRef {
        endpoint: lead.endpoint.clone(),
        session_id: FIRST_MANAGED_CHAT.to_owned().try_into().expect("id"),
    };
    let mut create = Box::pin(client.create(
        create_input(&lead, &stack.workspace, CREATE_FIRST),
        CALL_BUDGET,
    ));
    let registering = async {
        tokio::select! {
            () = stack.registration_hold.reached.cancelled() => {}
            outcome = &mut create => panic!("it settled before its registration: {outcome:?}"),
        }
    };
    let ((), mut server) = Box::pin(journey.with_new_server(registering)).await;
    let started = server.asked("thread/start").await;
    let configured = server.started.codex_home.join("config.toml");
    assert_one_set(&started, &configured);
    let account = Some(journey.account.as_uuid());
    assert_eq!(journey.stored_account(&launched).await, account);
    assert!(!journey.shared_server_heard_of(FIRST_MANAGED_CHAT).await);
    drop(create);
    runtime.shutdown().await.expect("the Host stops");
    // Nothing of it is left behind, and it was told once.
    let end = server.rest().await;
    let told = end.iter().filter(|event| **event == Event::ToldToStop);
    assert_eq!(told.count(), 1);

    stack.registration_hold.release.cancel();
    let runtime = journey.start_host().await;
    let access = lead_access(stack);
    // Watching it starts nothing.
    let watched = NativeObservation::attach(&access, launched.clone()).await;
    let refused = format!("{:?}", watched.err().expect("no server runs yet"));
    assert!(refused.contains("not running"), "{refused}");
    // Central finishes the registration first, as it does for every harness.
    while !matches!(
        stack.registration(&launched).await,
        Some(ProviderRegistrationState::Registered { .. })
    ) {
        tokio::task::yield_now().await;
    }
    let work = load(&access, launched.clone(), &lead, &stack.workspace);
    let ((), mut server) = Box::pin(journey.with_new_server(work)).await;
    let resumed = server.asked("thread/resume").await;
    assert_eq!(resumed["threadId"], FIRST_MANAGED_CHAT);
    // Its new server gave it the Router's tools again.
    assert_one_set(&resumed, &server.started.codex_home.join("config.toml"));
    assert!(
        !resumed
            .to_string()
            .contains(interactive_session_token_file::TOKEN_PREFIX)
    );
    // Now its events come from that server.
    let watched = NativeObservation::attach(&access, launched.clone()).await;
    let mut watched = watched.expect("a running server");
    server.thread(FIRST_MANAGED_CHAT, true).await;
    server.thread(FIRST_MANAGED_CHAT, false).await;
    let event = watched.next_message().await.expect("an event");
    assert_eq!(event["method"], "turn/completed");
    assert_eq!(journey.stored_account(&launched).await, account);
    assert!(!journey.shared_server_heard_of(FIRST_MANAGED_CHAT).await);
    runtime.shutdown().await.expect("the Host stops again");
    journey.close().await;
}

/// The other half: created without interruption, prompted, and closed.
#[tokio::test]
async fn a_new_session_works_on_its_accounts_server_until_it_is_closed() {
    let journey = Journey::new().await;
    let stack = &journey.stack;
    stack.registration_hold.release.cancel();
    let runtime = journey.start_host().await;
    let (lead, _) = admit_lead(stack, &runtime).await;
    let access = lead_access(stack);
    let work = ConversationClient::create_and_prompt(
        &access,
        ConversationCreatePromptInput {
            create: create_input(&lead, &stack.workspace, CREATE_FIRST),
            prompt_operation_id: None,
            message: PublicPromptContent::Agent {
                sender: lead.clone(),
                text: "the first turn".to_owned().try_into().expect("text"),
            },
            prompt_effort: None,
        },
        CALL_BUDGET,
        CancellationToken::new(),
    );
    let (created, mut server) = Box::pin(journey.with_new_server(work)).await;
    let created = created.expect("a managed Codex create and prompt");
    let ConversationCreatePromptOutcome::Prompt { prompt, .. } = created else {
        panic!("it did not create: {created:?}");
    };
    let ConversationOperationResult::Completed { target, .. } = *prompt else {
        panic!("its first turn did not complete: {prompt:?}");
    };
    assert_eq!(
        server.asked("turn/start").await["threadId"],
        FIRST_MANAGED_CHAT
    );
    stack.assert_registered(&target).await;
    let account = Some(journey.account.as_uuid());
    assert_eq!(journey.stored_account(&target).await, account);
    let accounts = runtime.harness_accounts().expect("accounts");
    let load = accounts.controller().load_snapshot_for(journey.account);
    assert_eq!(load.expect("its load").active_sessions, 1);
    assert!(!journey.shared_server_heard_of(FIRST_MANAGED_CHAT).await);
    runtime.shutdown().await.expect("the Host stops");
    journey.close().await;
}
