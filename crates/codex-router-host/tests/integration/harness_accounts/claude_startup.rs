//! The Host's boot Claude worker with accounts on and off, through real provider
//! startup: with accounts on it runs only under the owner's managed profile, in a
//! cleared environment, and its door is ready only after the worker initialized.
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use codex_router_host::{ExternalProviderLaunchBinding, ExternalProviderStartup};
use collaboration_protocol::{EndpointAvailability, ObservationTimestamp};
use router_clock::RuntimeClock;
use std::path::Path;
use switchboard_account_store::AccountStore;

/// Which fixture agent the wrapper starts.
#[derive(Clone, Copy)]
pub(super) enum Agent {
    Starts,
    FailsToInitialize,
    /// Serves sessions; every prompt reports a rejected five-hour limit that
    /// resets at `RATE_LIMIT_RESET_SECONDS`.
    RejectsUsage,
    HoldsUsageReport,
    History,
    /// Keeps its sessions in the account folder, and can hold a create.
    KeepsSessions,
}

/// The reset the usage agent reports: 201 s, 200.9 s after the fixture clock's start.
const RATE_LIMIT_RESET_SECONDS: i64 = 201;
const HELD_REPORT: &str = "held-usage-report";

/// A Host's directories and clock, which outlive any one run of it.
pub(super) struct HostHome {
    _root: tempfile::TempDir,
    pub(super) service: tempfile::TempDir,
    pub(super) root: PathBuf,
    pub(super) clock: Arc<ManualClock>,
}
impl HostHome {
    pub(super) fn new() -> Self {
        let (root_dir, _) = isolated();
        let (service, _) = isolated();
        Self {
            root: root_dir.path().canonicalize().unwrap(),
            _root: root_dir,
            service,
            clock: clock(),
        }
    }
}

pub(super) struct Boot {
    pub(super) home: HostHome,
    pub(super) root: PathBuf,
    pub(super) clock: Arc<ManualClock>,
    pub(super) client: collaboration_client::CollaborationClient,
    pub(super) runtime: CollaborationRuntime,
    pub(super) available: bool,
    /// The environment the launched child saw, if a child was launched.
    child_environment: Option<Vec<(String, String)>>,
}

impl Boot {
    /// Stop this run of the Host, keeping its directories for the next one.
    pub(super) async fn stop(self) -> HostHome {
        self.runtime.shutdown().await.unwrap();
        self.home
    }
}

pub(super) fn owner() -> PersonId {
    String::from(key(2)).parse().unwrap()
}

pub(super) fn claude_profile(seed: u8, owner: PersonId) -> AccountProfile {
    AccountProfile {
        profile_id: key(seed),
        label: ProfileLabel::try_from(format!("claude-{seed}")).unwrap(),
        harness: AccountHarnessKind::Claude,
        owner_person_id: owner,
        auth_method: HarnessAuthMethod::OAuth,
        local_principal_digest: None,
        admin_status: ProfileAdminStatus::Enabled,
        credit_usage_policy: switchboard_account_contracts::CreditUsagePolicy::Disallow,
        weekly_quota_floor_bps: None,
        created_at_ms: 1,
        updated_at_ms: 1,
        principal_slot_id: Some(PrincipalSlotId::new_v7(1, [seed; 10])),
    }
}

/// An agent of either harness that keeps its sessions in its account's own folder.
pub(super) fn account_session_agent(path: &Path) -> PathBuf {
    let node = node_test_fixture::node_executable().unwrap();
    let program = include_str!("account-session-agent.ts");
    // Node runs a file as TypeScript by its name.
    let program_path = path.with_extension("ts");
    std::fs::write(&program_path, format!("#!{}\n{program}", node.display())).unwrap();
    std::fs::set_permissions(&program_path, std::fs::Permissions::from_mode(0o700)).unwrap();
    program_path
}

/// Record the managed launch inputs, then become the fixture agent.
fn recording_agent(root: &Path, agent: Agent) -> PathBuf {
    let fixture = root.join("fixture-agent.ts");
    let (program, configuration) = match agent {
        Agent::History => return super::older_sessions::recording_agent(root),
        Agent::KeepsSessions => return account_session_agent(&root.join("claude-agent-acp")),
        Agent::Starts => (
            "host-composition-agent.ts",
            serde_json::json!({ "mode": "startup" }),
        ),
        Agent::FailsToInitialize => (
            "host-composition-agent.ts",
            serde_json::json!({ "mode": "failure" }),
        ),
        Agent::RejectsUsage => (
            "claude-usage-agent.ts",
            serde_json::json!({ "resetsAt": RATE_LIMIT_RESET_SECONDS }),
        ),
        Agent::HoldsUsageReport => (
            "claude-usage-agent.ts",
            serde_json::json!({
                "resetsAt": RATE_LIMIT_RESET_SECONDS,
                "holdReport": root.join(HELD_REPORT),
            }),
        ),
    };
    node_test_fixture::write_node_fixture(&fixture, program, &configuration).unwrap();
    let wrapper = root.join("claude-agent-acp");
    let record = environment_recorder(
        &root.join("child-env"),
        &[
            "CLAUDE_CONFIG_DIR",
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST",
            "HOME",
            "PATH",
            "NEXTEST",
            "CARGO",
            "CARGO_MANIFEST_DIR",
            "NEXTEST_RUN_ID",
            "NEXTEST_PROFILE",
            "CLAUDE_CODE_SYNC_PLUGIN_INSTALL",
        ],
    );
    std::fs::write(
        &wrapper,
        format!("#!/bin/sh\n{record}exec '{}'\n", fixture.display()),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
    wrapper
}

/// The global `claude` the boot worker binds, signed in for any isolated profile:
/// account sign-in probes run this same executable.
fn declare_signed_in_global_claude(root: &Path, environment: &mut Vec<(String, String)>) {
    let directory = root.join("global-claude");
    std::fs::create_dir_all(&directory).unwrap();
    let claude = directory.join("claude");
    std::fs::write(
        &claude,
        "#!/bin/sh\nif [ \"$1 $2 $3\" != \"auth status --json\" ]; then exit 2; fi\n\
         printf '{\"loggedIn\":true,\"authMethod\":\"oauth_token\",\"apiProvider\":\"firstParty\",\"configDirectory\":\"%s\"}\\n' \"$CLAUDE_CONFIG_DIR\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o700)).unwrap();
    let inherited = std::env::var("PATH").unwrap_or_default();
    environment.push((
        "PATH".to_owned(),
        format!("{}:{inherited}", directory.display()),
    ));
}

pub(super) async fn boot(
    accounts: bool,
    profiles: &[AccountProfile],
    host_owner: Option<PersonId>,
    agent: Agent,
) -> Boot {
    boot_in(HostHome::new(), accounts, profiles, host_owner, agent).await
}

pub(super) async fn boot_in(
    home: HostHome,
    accounts: bool,
    profiles: &[AccountProfile],
    host_owner: Option<PersonId>,
    agent: Agent,
) -> Boot {
    let (root, clock) = (home.root.clone(), home.clock.clone());
    let service = &home.service;
    if !profiles.is_empty() {
        let store = AccountStore::open(&root.join(HARNESS_ACCOUNTS_DATABASE))
            .await
            .unwrap();
        for profile in profiles {
            store.save_profile(profile).await.unwrap();
        }
        store.close().await.unwrap();
    }
    let mut binding =
        ExternalProviderLaunchBinding::claude(recording_agent(&root, agent), Vec::new()).unwrap();
    declare_signed_in_global_claude(&root, &mut binding.launch.environment);
    // The legacy loopback proxy pair, as the accounts-off Host configures it.
    binding.launch.environment.extend([
        (
            "ANTHROPIC_BASE_URL".to_owned(),
            "http://127.0.0.1:9/anthropic".to_owned(),
        ),
        ("ANTHROPIC_AUTH_TOKEN".to_owned(), "proxy-canary".to_owned()),
    ]);
    if matches!(agent, Agent::History) {
        binding
            .launch
            .environment
            .push(("HOME".into(), root.display().to_string()));
        if root.join("missing-token").exists() {
            binding
                .launch
                .environment
                .retain(|(name, _)| name != "ANTHROPIC_AUTH_TOKEN");
        }
    }
    let mut runtime = CollaborationRuntime::start_with_account_providers(
        CollaborationRuntimeInputs {
            mcp_stdio_bridge: None,
            directory: service.path().to_owned(),
            codex_home: root.join("codex"),
            backend_socket: root.join("backend.sock"),
            mcp_bind: "127.0.0.1:0".parse().unwrap(),
            native_schema: None,
            peer_registry_directory: None,
            remote_control_server_name: None,
            owner_human_id: host_owner.map(|person| {
                message_board::HumanId::try_from(person.as_str().to_owned()).unwrap()
            }),
        },
        clock.clone(),
        accounts.then(|| root.clone()),
        vec![ExternalProviderStartup::Launch(binding)],
    )
    .await
    .unwrap();
    runtime
        .backend_ready(
            ObservationTimestamp::try_from("2026-12-23T12:00:00Z".to_owned()).unwrap(),
            None,
        )
        .await
        .unwrap();
    let client =
        collaboration_client::CollaborationClient::connect(service.path(), "claude-startup", "1")
            .await
            .unwrap();
    let available = client
        .list_endpoints()
        .await
        .unwrap()
        .endpoints
        .iter()
        .find(|endpoint| String::from(endpoint.endpoint.endpoint_id.clone()) == "claude-local")
        .map(|endpoint| {
            matches!(
                endpoint.availability,
                EndpointAvailability::Available { .. }
            )
        })
        .unwrap();
    let child_environment = recorded_environment(&root.join("child-env"));
    Boot {
        home,
        root,
        clock,
        client,
        runtime,
        available,
        child_environment,
    }
}

fn value<'a>(environment: &'a [(String, String)], name: &str) -> Option<&'a str> {
    environment
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

/// Runner variables should survive both managed and unmanaged launches.
fn runner_ambient(environment: &[(String, String)]) -> bool {
    environment
        .iter()
        .any(|(name, _)| name.starts_with("NEXTEST") || name.starts_with("CARGO"))
}

#[tokio::test]
async fn with_accounts_the_boot_worker_uses_the_owners_compiled_profile_and_tool_environment() {
    let profile = claude_profile(3, owner());
    let home = HostHome::new();
    let personal_home = home.root.join(".claude");
    std::fs::create_dir(&personal_home).unwrap();
    std::fs::write(personal_home.join("CLAUDE.md"), "fixture instructions").unwrap();
    std::fs::write(
        personal_home.join("settings.json"),
        br#"{"env":{"ANTHROPIC_MODEL":"fixture","ANTHROPIC_API_KEY":"foreign"}}"#,
    )
    .unwrap();
    let boot = boot_in(
        home,
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::Starts,
    )
    .await;
    assert!(boot.available);
    let environment = boot.child_environment.as_deref().unwrap();
    let config_dir = boot
        .root
        .join("accounts/claude")
        .join(String::from(profile.profile_id))
        .join("config");
    assert_eq!(value(environment, "CLAUDE_CONFIG_DIR"), config_dir.to_str());
    assert_eq!(value(environment, "ANTHROPIC_BASE_URL"), None);
    assert_eq!(value(environment, "ANTHROPIC_AUTH_TOKEN"), None);
    assert!(
        runner_ambient(environment),
        "the worker lost normal tool variables"
    );
    assert_eq!(
        value(environment, "HOME"),
        std::env::var("HOME").ok().as_deref()
    );
    assert_eq!(
        value(environment, "CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST"),
        None
    );
    assert_eq!(
        value(environment, "CLAUDE_CODE_SYNC_PLUGIN_INSTALL"),
        Some("1")
    );
    assert_eq!(
        std::fs::read_link(config_dir.join("CLAUDE.md")).unwrap(),
        personal_home.join("CLAUDE.md")
    );
    let settings = std::fs::read(config_dir.join("settings.json")).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&settings).unwrap(),
        serde_json::json!({"env":{"ANTHROPIC_MODEL":"fixture"}})
    );
    let accounts = boot.runtime.harness_accounts().unwrap();
    assert!(matches!(
        accounts.claude_door_state(profile.profile_id).unwrap(),
        Some(claude_account_adapter::RuntimeState::Ready { .. })
    ));
    boot.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_worker_that_fails_to_initialize_backs_its_account_door_off() {
    let profile = claude_profile(3, owner());
    let boot = boot(
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::FailsToInitialize,
    )
    .await;
    assert!(!boot.available);
    let environment = boot.child_environment.as_deref().unwrap();
    assert_eq!(value(environment, "ANTHROPIC_BASE_URL"), None);
    let accounts = boot.runtime.harness_accounts().unwrap();
    assert!(matches!(
        accounts.claude_door_state(profile.profile_id).unwrap(),
        Some(claude_account_adapter::RuntimeState::Unhealthy { .. })
    ));
    boot.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn without_a_usable_owner_profile_claude_is_unavailable_and_never_launched() {
    let someone_else: PersonId = String::from(key(9)).parse().unwrap();
    let cases: [(&str, Vec<AccountProfile>, Option<PersonId>); 3] = [
        ("missing", Vec::new(), Some(owner())),
        (
            "wrong person",
            vec![claude_profile(3, someone_else)],
            Some(owner()),
        ),
        ("no owner", vec![claude_profile(3, owner())], None),
    ];
    for (case, profiles, host_owner) in cases {
        let boot = boot(true, &profiles, host_owner, Agent::Starts).await;
        assert!(!boot.available, "{case}");
        assert!(
            boot.child_environment.is_none(),
            "{case}: a child was launched"
        );
        let accounts = boot.runtime.harness_accounts().unwrap();
        for profile in &profiles {
            assert_eq!(
                accounts.claude_door_state(profile.profile_id).unwrap(),
                None,
                "{case}"
            );
        }
        boot.runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn without_accounts_the_boot_worker_keeps_the_legacy_environment() {
    let boot = boot(false, &[], Some(owner()), Agent::Starts).await;
    assert!(boot.available);
    assert!(boot.runtime.harness_accounts().is_none());
    let environment = boot.child_environment.as_deref().unwrap();
    assert_eq!(
        value(environment, "ANTHROPIC_BASE_URL"),
        Some("http://127.0.0.1:9/anthropic")
    );
    assert_eq!(
        value(environment, "ANTHROPIC_AUTH_TOKEN"),
        Some("proxy-canary")
    );
    assert_eq!(
        value(environment, "CLAUDE_CONFIG_DIR"),
        std::env::var("CLAUDE_CONFIG_DIR").ok().as_deref()
    );
    assert!(
        runner_ambient(environment),
        "the legacy child inherits the Host environment"
    );
    boot.runtime.shutdown().await.unwrap();
}

pub(super) fn human() -> collaboration_protocol::ProviderIdentity {
    collaboration_protocol::ProviderIdentity::try_human("owner".into()).unwrap()
}

/// A real Claude session on the boot worker, created through the collaboration API.
pub(super) async fn create_claude_session(
    boot: &Boot,
) -> (collaboration_protocol::SessionRef, SessionRef) {
    create_claude_session_by(boot, human()).await
}

/// An ordinary create on the managed Claude endpoint, on behalf of `creator`.
pub(super) async fn claude_create_request(
    boot: &Boot,
    creator: collaboration_protocol::ProviderIdentity,
) -> collaboration_protocol::ConversationCreateRequest {
    create_request_on(&boot.client, &boot.root, "claude-local", creator).await
}

/// An ordinary create in `root` on the endpoint with this id.
pub(super) async fn create_request_on(
    client: &collaboration_client::CollaborationClient,
    root: &Path,
    endpoint_id: &str,
    creator: collaboration_protocol::ProviderIdentity,
) -> collaboration_protocol::ConversationCreateRequest {
    let endpoint = client
        .list_endpoints()
        .await
        .unwrap()
        .endpoints
        .into_iter()
        .find(|endpoint| String::from(endpoint.endpoint.endpoint_id.clone()) == endpoint_id)
        .unwrap()
        .endpoint;
    collaboration_protocol::ConversationCreateRequest {
        operation_id: collaboration_protocol::OperationId::generate(),
        endpoint,
        generation: None,
        working_directory: root.to_str().unwrap().to_owned().try_into().unwrap(),
        created_by: creator,
        approver: human(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        settings: Some(collaboration_protocol::ProviderRequestedSettings {
            mode: Some("default".into()),
            ..Default::default()
        }),
        work_roots: vec![],
        target_machine_id: None,
        full_access_approval_id: None,
    }
}

/// The same create, on behalf of `creator`: a session creator is its parent.
pub(super) async fn create_claude_session_by(
    boot: &Boot,
    creator: collaboration_protocol::ProviderIdentity,
) -> (collaboration_protocol::SessionRef, SessionRef) {
    let target = create_target(boot, creator).await;
    let accounts = boot.runtime.harness_accounts().unwrap();
    let session = SessionRef {
        machine_id: accounts.enrolled_machine_for_test().clone(),
        session_id: String::from(target.session_id.clone()).parse().unwrap(),
    };
    (target, session)
}

pub(super) async fn create_target(
    boot: &Boot,
    creator: collaboration_protocol::ProviderIdentity,
) -> collaboration_protocol::SessionRef {
    try_create_target(boot, creator).await.unwrap()
}

pub(super) async fn try_create_target(
    boot: &Boot,
    creator: collaboration_protocol::ProviderIdentity,
) -> Result<collaboration_protocol::SessionRef, String> {
    let created = crate::provider_conversation_submission::create_provider_conversation(
        &boot.client,
        claude_create_request(boot, creator).await,
    )
    .await
    .map_err(|error| format!("{error:?}"))?;
    // A pending create has no session yet.
    match created {
        collaboration_protocol::ConversationCreateOutcome::Created { target, .. }
        | collaboration_protocol::ConversationCreateOutcome::CreatedWithoutSettings {
            target,
            ..
        } => Some(target),
        collaboration_protocol::ConversationCreateOutcome::Pending { .. } => None,
    }
    .ok_or_else(|| "pending create".to_owned())
}

pub(super) fn claude_scope(boot: &Boot, owner: &PersonId) -> ExhaustionScope {
    ExhaustionScope {
        harness: AccountHarnessKind::Claude,
        machine_id: boot
            .runtime
            .harness_accounts()
            .unwrap()
            .enrolled_machine_for_test()
            .clone(),
        owner_person_id: owner.clone(),
    }
}

async fn claude_endpoint_retired(boot: &Boot) -> bool {
    let availability = boot
        .client
        .list_endpoints()
        .await
        .unwrap()
        .endpoints
        .into_iter()
        .find(|endpoint| String::from(endpoint.endpoint.endpoint_id.clone()) == "claude-local")
        .unwrap()
        .availability;
    match availability {
        EndpointAvailability::Unavailable { reason, .. } => {
            assert_eq!(String::from(reason), "provider process retired");
            true
        }
        EndpointAvailability::Available { .. } | EndpointAvailability::Unprobed => false,
    }
}

/// When the boot worker retires, its confirmed epoch ends: the account door turns
/// unhealthy, a session confirmed on that epoch can no longer dispatch, and it
/// comes back only by restoring onto its pin once the backoff has passed.
#[tokio::test]
async fn retiring_the_boot_worker_invalidates_its_confirmed_epoch() {
    let profile = claude_profile(3, owner());
    let boot = boot(
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::RejectsUsage,
    )
    .await;
    assert!(boot.available);
    let accounts = boot.runtime.harness_accounts().unwrap();
    let Some(claude_account_adapter::RuntimeState::Ready { epoch }) =
        accounts.claude_door_state(profile.profile_id).unwrap()
    else {
        panic!("the boot worker never confirmed its epoch");
    };
    let (_, session) = create_claude_session(&boot).await;
    // The ordinary create pinned the session to the boot worker's profile and made
    // it dispatchable on that worker's epoch.
    let id = profile.profile_id;
    assert_eq!(accounts.pinned_profile_for_test(&session).await, Some(id));
    accounts
        .validate_claude_prompt_dispatch(&session, id, epoch)
        .unwrap();
    let scope = claude_scope(&boot, &owner());
    let owner = owner();
    let active = [session.clone()];
    let request = PoolRequest {
        scope: &scope,
        requester: &owner,
        limit_id: None,
        active_sessions: &active,
    };

    // Stop the worker while the Host can still publish its retirement.
    boot.runtime
        .provider_supervisor_for_test()
        .unwrap()
        .shutdown()
        .await
        .unwrap();
    wait_for_account_state(
        "the Host to publish the Claude worker's retirement",
        async || claude_endpoint_retired(&boot).await,
    )
    .await;
    assert!(matches!(
        accounts.claude_door_state(id).unwrap(),
        Some(claude_account_adapter::RuntimeState::Unhealthy { last_epoch, .. }) if last_epoch == epoch
    ));
    assert!(
        accounts
            .validate_claude_prompt_dispatch(&session, id, epoch)
            .is_err()
    );
    assert!(
        accounts
            .restore_pinned_claude_session(&request, &session)
            .await
            .is_err(),
        "a restore inside the crash backoff"
    );
    boot.clock.advance(Duration::from_secs(1)).unwrap();
    let (restored, next, _guard) = accounts
        .restore_pinned_claude_session(&request, &session)
        .await
        .unwrap();
    assert_eq!(restored, id);
    assert!(next.epoch > epoch);
    assert_eq!(
        next.mode,
        LaunchMode::RestorePinned {
            session: session.clone()
        }
    );
    boot.runtime.shutdown().await.unwrap();
}

/// The session ids each profile's own worker ran a turn for, in order.
pub(super) fn turns_under(boot: &Boot, profile: &AccountProfile) -> Vec<String> {
    let turns = boot
        .root
        .join("accounts/claude")
        .join(String::from(profile.profile_id))
        .join("config/turns");
    std::fs::read_to_string(turns)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// One prompt through the ordinary collaboration entry.
pub(super) async fn prompt_claude(boot: &Boot, target: &collaboration_protocol::SessionRef) {
    assert!(try_prompt(boot, target).await);
}

/// The same prompt: whether the Host took it.
pub(super) async fn try_prompt(boot: &Boot, target: &collaboration_protocol::SessionRef) -> bool {
    prompt_result(boot, target).await.is_ok()
}

pub(super) async fn prompt_result(
    boot: &Boot,
    target: &collaboration_protocol::SessionRef,
) -> Result<(), String> {
    crate::provider_conversation_submission::submit_provider_prompt(
        &boot.client,
        collaboration_protocol::ConversationPromptRequest {
            operation_id: collaboration_protocol::OperationId::generate(),
            target: target.clone(),
            generation: None,
            requested_by: human(),
            approver: human(),
            prompt: collaboration_protocol::MessageContent::HumanUser {
                text: collaboration_protocol::MessageText::try_from("go".to_owned()).unwrap(),
            },
            delivery: collaboration_protocol::MessageDelivery::Queue,
            input_id: None,
        },
    )
    .await
    .map(drop)
    .map_err(|error| format!("{error:?}"))
}

/// One prompt through the ordinary collaboration entry, finished once the turn
/// shows up under the profile expected to run it.
pub(super) async fn prompt_and_wait(
    boot: &Boot,
    target: &collaboration_protocol::SessionRef,
    runs_under: &AccountProfile,
) {
    let before = turns_under(boot, runs_under).len();
    prompt_claude(boot, target).await;
    let session = String::from(target.session_id.clone());
    wait_for_account_state(
        "the pinned profile to record this session's turn",
        async || {
            let turns = turns_under(boot, runs_under);
            turns.len() > before && turns.last() == Some(&session)
        },
    )
    .await;
}

pub(super) async fn wait_until_blocked(
    accounts: &codex_router_host::HarnessAccountsRuntime,
    id: AccountProfileId,
) {
    wait_for_account_state(
        "the worker's rate-limit report in the account state",
        async || {
            accounts
                .controller()
                .quota_health(id)
                .unwrap()
                .is_some_and(|health| health.ordinary_usage_allowed == Some(false))
        },
    )
    .await;
}

#[tokio::test]
async fn a_rate_limit_report_held_past_ten_thousand_yields_still_blocks_the_profile() {
    let profile = claude_profile(3, owner());
    let boot = boot(
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::HoldsUsageReport,
    )
    .await;
    let accounts = boot.runtime.harness_accounts().unwrap();
    let (target, session) = create_claude_session(&boot).await;
    let receipt = boot.root.join(HELD_REPORT);
    let blocked = || {
        accounts
            .controller()
            .quota_health(profile.profile_id)
            .unwrap()
            .is_some_and(|health| health.ordinary_usage_allowed == Some(false))
    };

    // The prompt itself waits for the worker's reply. Drive it alongside the release.
    let ((), blocked_at_return) = tokio::join!(prompt_claude(&boot, &target), async {
        wait_for_account_state("the worker to hold the rate-limit report", async || {
            receipt.exists()
        })
        .await;
        assert_eq!(turns_under(&boot, &profile), [session.session_id.as_str()]);
        // Poll the waiter first on every turn. The old helper returns before
        // release on the poll that finishes the last yield. Snapshot it there.
        let (observed, ()) = tokio::join!(
            biased;
            async {
                wait_until_blocked(accounts, profile.profile_id).await;
                blocked()
            },
            async {
                for _ in 0..10_000 {
                    tokio::task::yield_now().await;
                }
                assert!(!blocked(), "the held report reached the controller early");
                node_test_fixture::release_fixture(&receipt, ".release").unwrap();
            }
        );
        observed
    });
    boot.runtime.shutdown().await.unwrap();
    assert!(
        blocked_at_return,
        "the wait ended before the worker's rate-limit report reached the controller"
    );
}

/// Ordinary creates pick the worker by account: after a live rejection on the
/// first profile, the next session is created on the second profile's own worker
/// and runs its turns under that profile's configuration, the first session keeps
/// running under its pin, and from the reset a new session runs under the first
/// profile again. Nothing here selects, pins or reports a rate limit by hand.
#[tokio::test]
async fn ordinary_creates_fail_over_to_another_profiles_worker_and_return_at_the_reset() {
    let first = claude_profile(3, owner());
    let mut second = claude_profile(4, owner());
    second.created_at_ms = 2;
    second.updated_at_ms = 2;
    let boot = boot(
        true,
        &[first.clone(), second.clone()],
        Some(owner()),
        Agent::RejectsUsage,
    )
    .await;
    assert!(boot.available);
    let accounts = boot.runtime.harness_accounts().unwrap();
    let controller = accounts.controller();
    // Only the first profile is eligible for the first session.
    controller
        .set_admin_status(second.profile_id, ProfileAdminStatus::Disabled)
        .await
        .unwrap();
    let (one_target, one) = create_claude_session(&boot).await;
    assert_eq!(
        accounts.pinned_profile_for_test(&one).await,
        Some(first.profile_id)
    );
    prompt_and_wait(&boot, &one_target, &first).await;
    wait_until_blocked(accounts, first.profile_id).await;

    controller
        .set_admin_status(second.profile_id, ProfileAdminStatus::Enabled)
        .await
        .unwrap();
    let (two_target, two) = create_claude_session(&boot).await;
    assert_eq!(
        accounts.pinned_profile_for_test(&two).await,
        Some(second.profile_id)
    );
    prompt_and_wait(&boot, &two_target, &second).await;
    assert!(!turns_under(&boot, &first).contains(&String::from(two_target.session_id.clone())));

    // The first session never moves: its next turn still runs under its own profile.
    assert_eq!(
        accounts.pinned_profile_for_test(&one).await,
        Some(first.profile_id)
    );
    prompt_and_wait(&boot, &one_target, &first).await;
    assert!(!turns_under(&boot, &second).contains(&String::from(one_target.session_id.clone())));

    // From the reset instant the first profile serves new sessions again.
    let reset_ms = RATE_LIMIT_RESET_SECONDS * 1000;
    let now_ms = boot.clock.utc_now().timestamp_millis();
    boot.clock
        .advance(Duration::from_millis(
            u64::try_from(reset_ms - now_ms).unwrap(),
        ))
        .unwrap();
    controller
        .set_admin_status(second.profile_id, ProfileAdminStatus::Disabled)
        .await
        .unwrap();
    let (three_target, three) = create_claude_session(&boot).await;
    assert_eq!(
        accounts.pinned_profile_for_test(&three).await,
        Some(first.profile_id)
    );
    prompt_and_wait(&boot, &three_target, &first).await;
    boot.runtime.shutdown().await.unwrap();
}

/// One line of the usage agent's `prompts` file.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct GivenPrompt {
    session_id: String,
    text: String,
}

/// The prompts a session was given on its profile's own worker, in order.
pub(super) fn prompts_to(
    boot: &Boot,
    profile: &AccountProfile,
    target: &collaboration_protocol::SessionRef,
) -> Vec<String> {
    let prompts = boot
        .root
        .join("accounts/claude")
        .join(String::from(profile.profile_id))
        .join("config/prompts");
    let session = String::from(target.session_id.clone());
    std::fs::read_to_string(prompts)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str::<GivenPrompt>(line).unwrap())
        .filter(|given| given.session_id == session)
        .map(|given| given.text)
        .collect()
}

/// The whole live path, nothing called by hand: real workers report rejections over
/// ACP, the hub and the usage feed carry them to the controller, and the Host's own
/// notice bridge prompts the delegate's parent, itself a live managed session. The
/// delegate's profile runs out first, while the parent's still serves; the parent's
/// running out exhausts the pool, and the parent is told once however often the
/// delegate is rejected again.
#[tokio::test]
async fn live_rejections_prompt_the_delegates_parent_once_when_the_pool_runs_out() {
    let delegate_profile = claude_profile(3, owner());
    let mut parent_profile = claude_profile(4, owner());
    parent_profile.created_at_ms = 2;
    parent_profile.updated_at_ms = 2;
    let boot = boot(
        true,
        &[delegate_profile.clone(), parent_profile.clone()],
        Some(owner()),
        Agent::RejectsUsage,
    )
    .await;
    assert!(boot.available);
    let accounts = boot.runtime.harness_accounts().unwrap();
    let controller = accounts.controller();
    let set_status = async |profile: &AccountProfile, status| {
        controller
            .set_admin_status(profile.profile_id, status)
            .await
            .unwrap();
    };
    set_status(&delegate_profile, ProfileAdminStatus::Disabled).await;
    let (parent_target, parent) = create_claude_session(&boot).await;
    set_status(&delegate_profile, ProfileAdminStatus::Enabled).await;
    set_status(&parent_profile, ProfileAdminStatus::Disabled).await;
    let (delegate_target, delegate) = create_claude_session_by(
        &boot,
        collaboration_protocol::ProviderIdentity::Session(parent_target.clone()),
    )
    .await;
    set_status(&parent_profile, ProfileAdminStatus::Enabled).await;
    assert_eq!(
        accounts.pinned_profile_for_test(&parent).await,
        Some(parent_profile.profile_id)
    );
    assert_eq!(
        accounts.pinned_profile_for_test(&delegate).await,
        Some(delegate_profile.profile_id)
    );

    prompt_and_wait(&boot, &delegate_target, &delegate_profile).await;
    wait_until_blocked(accounts, delegate_profile.profile_id).await;
    assert!(
        prompts_to(&boot, &parent_profile, &parent_target).is_empty(),
        "the parent was told while its own profile still served"
    );

    prompt_claude(&boot, &parent_target).await;
    let mut told = Vec::new();
    wait_for_account_state("the parent's prompt and exhaustion notice", async || {
        told = prompts_to(&boot, &parent_profile, &parent_target);
        told.len() >= 2
    })
    .await;
    let [asked, notice]: &[String; 2] = told.as_slice().try_into().unwrap();
    assert_eq!(asked, "go");
    assert!(
        notice.starts_with("All accounts exhausted")
            && notice.contains(&format!(
                "earliest_reset_at_ms={}",
                RATE_LIMIT_RESET_SECONDS * 1000
            )),
        "{notice}"
    );

    // Only the delegate reports against its profile, so an observation stamped with
    // each new instant proves that repeat went through the feed to the controller.
    for _ in 0..2 {
        boot.clock.advance(Duration::from_millis(1)).unwrap();
        let now_ms = boot.clock.utc_now().timestamp_millis();
        prompt_and_wait(&boot, &delegate_target, &delegate_profile).await;
        wait_for_account_state(
            "the delegate's repeated rejection at the new observation time",
            async || {
                controller
                    .quota_health(delegate_profile.profile_id)
                    .unwrap()
                    .is_some_and(|health| health.observed_at_ms == now_ms)
            },
        )
        .await;
    }
    assert_eq!(prompts_to(&boot, &parent_profile, &parent_target), told);
    boot.runtime.shutdown().await.unwrap();
}
