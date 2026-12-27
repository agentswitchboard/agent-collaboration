//! Claude with accounts on and off, through real provider startup. With accounts on, the
//! program first runs without an account to tell what it can do; a worker runs only under
//! the owner's managed profile, in a cleared environment, once a session needs it.
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use codex_router_host::{ExternalProviderLaunchBinding, ExternalProviderStartup};
use collaboration_protocol::{EndpointAvailability, ObservationTimestamp};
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
pub(super) const RATE_LIMIT_RESET_SECONDS: i64 = 201;
pub(super) const HELD_REPORT: &str = "held-usage-report";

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
    /// What the program saw that ran while the Host started, if one did.
    pub(super) child_environment: Option<Vec<(String, String)>>,
}

impl Boot {
    /// What the program saw that started last.
    fn last_environment(&self) -> Vec<(String, String)> {
        recorded_environment(&self.root.join("child-env")).unwrap()
    }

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

/// The global `claude` a worker binds, signed in for any isolated profile:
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
async fn with_accounts_a_worker_uses_the_owners_compiled_profile_and_tool_environment() {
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
        Agent::RejectsUsage,
    )
    .await;
    assert!(boot.available);
    // The program that told its capabilities ran in an empty home of its own, now deleted.
    let signed_out = boot.child_environment.as_deref().unwrap();
    let empty_home = boot.root.join("capability-home-claude");
    assert_eq!(value(signed_out, "CLAUDE_CONFIG_DIR"), empty_home.to_str());
    assert_eq!(value(signed_out, "HOME"), empty_home.to_str());
    assert_eq!(value(signed_out, "ANTHROPIC_AUTH_TOKEN"), None);
    assert!(!empty_home.exists());
    let accounts = boot.runtime.harness_accounts().unwrap();
    let state = accounts.claude_door_state(profile.profile_id).unwrap();
    assert_eq!(state, None, "no session needs a worker yet");

    create_claude_session(&boot).await;
    let environment = boot.last_environment();
    let environment = environment.as_slice();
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
    let mut expected = serde_json::json!({"env":{"ANTHROPIC_MODEL":"fixture"}});
    switchboard_harness_baseline::allow_in_claude(expected.as_object_mut().unwrap()).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&settings).unwrap(),
        expected
    );
    let accounts = boot.runtime.harness_accounts().unwrap();
    assert!(matches!(
        accounts.claude_door_state(profile.profile_id).unwrap(),
        Some(claude_account_adapter::RuntimeState::Ready { .. })
    ));
    boot.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_program_that_fails_to_initialize_leaves_the_endpoint_closed_and_no_account_touched() {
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
    assert_eq!(
        accounts.claude_door_state(profile.profile_id).unwrap(),
        None
    );
    boot.runtime.shutdown().await.unwrap();
}

/// The endpoint opens for the account that is signed in later. Without an owner there is
/// nobody whose account it could be.
#[tokio::test]
async fn without_a_usable_account_claude_opens_and_runs_no_worker() {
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
        let owned = host_owner.is_some();
        let boot = boot(true, &profiles, host_owner, Agent::RejectsUsage).await;
        assert_eq!(boot.available, owned, "{case}");
        assert_eq!(boot.child_environment.is_some(), owned, "{case}");
        if owned {
            let refused = try_create_target(&boot, human()).await.unwrap_err();
            assert!(refused.contains("Machines page"), "{case}: {refused}");
            let last = boot.last_environment();
            assert_eq!(Some(&last), boot.child_environment.as_ref(), "{case}");
        }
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

/// A real Claude session, created through the collaboration API.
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

/// When a worker retires, its confirmed epoch ends: the account door turns unhealthy and
/// a session confirmed on that epoch can no longer dispatch.
#[tokio::test]
async fn retiring_a_worker_invalidates_its_confirmed_epoch() {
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
    let (_, session) = create_claude_session(&boot).await;
    let Some(claude_account_adapter::RuntimeState::Ready { epoch }) =
        accounts.claude_door_state(profile.profile_id).unwrap()
    else {
        panic!("the worker never confirmed its epoch");
    };
    // The ordinary create pinned the session to the worker's profile and made it
    // dispatchable on that worker's epoch.
    let id = profile.profile_id;
    assert_eq!(accounts.pinned_profile_for_test(&session).await, Some(id));
    accounts
        .validate_claude_prompt_dispatch(&session, id, epoch)
        .unwrap();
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
    boot.runtime.shutdown().await.unwrap();
}

/// The settings folder of an account, also before any program ran in it.
pub(super) fn account_folder(boot: &Boot, profile: &AccountProfile) -> PathBuf {
    use std::os::unix::fs::DirBuilderExt;
    let folder = program_folder(boot, profile);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)
        .unwrap();
    folder
}

/// The folder an account's program takes its settings from.
pub(super) fn program_folder(boot: &Boot, profile: &AccountProfile) -> PathBuf {
    let id = String::from(profile.profile_id);
    if profile.harness == AccountHarnessKind::Antigravity {
        boot.root
            .join("accounts/antigravity")
            .join(id)
            .join("gemini")
    } else {
        boot.root.join("accounts/claude").join(id).join("config")
    }
}

/// The lines a fixture program wrote to `name` in the account's own folder.
pub(super) fn written_under(boot: &Boot, profile: &AccountProfile, name: &str) -> Vec<String> {
    std::fs::read_to_string(program_folder(boot, profile).join(name))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The session ids each profile's own worker ran a turn for, in order.
pub(super) fn turns_under(boot: &Boot, profile: &AccountProfile) -> Vec<String> {
    written_under(boot, profile, "turns")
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
