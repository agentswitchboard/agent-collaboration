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
    /// Serves sessions; each load waits until the test releases it.
    HoldsLoads,
}

/// The reset the usage agent reports: 201 s, 200.9 s after the fixture clock's start.
const RATE_LIMIT_RESET_SECONDS: i64 = 201;
const HELD_REPORT: &str = "held-usage-report";
pub(super) const HELD_LOADS: &str = "held-loads";

/// A Host's directories and clock, which outlive any one run of it.
pub(super) struct HostHome {
    _root: tempfile::TempDir,
    service: tempfile::TempDir,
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
    home: HostHome,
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
        credential: CredentialClass::Personal {
            owner_person_id: owner,
        },
        admin_status: ProfileAdminStatus::Enabled,
        home: ProfileHomeKind::ManagedIsolated,
        credit_usage_policy: switchboard_account_contracts::CreditUsagePolicy::Disallow,
        weekly_quota_floor_bps: None,
        created_at_ms: 1,
        updated_at_ms: 1,
        principal_slot_id: Some(PrincipalSlotId::new_v7(1, [seed; 10])),
    }
}

/// A provider executable that records its whole environment, then becomes the agent.
fn recording_agent(root: &Path, agent: Agent) -> PathBuf {
    let fixture = root.join("fixture-agent.ts");
    let (program, configuration) = match agent {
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
        Agent::HoldsLoads => (
            "claude-usage-agent.ts",
            serde_json::json!({
                "resetsAt": RATE_LIMIT_RESET_SECONDS,
                "holdLoad": root.join(HELD_LOADS),
            }),
        ),
    };
    node_test_fixture::write_node_fixture(&fixture, program, &configuration).unwrap();
    let wrapper = root.join("claude-agent-acp");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\n/usr/bin/env -0 > '{}'\nexec '{}'\n",
            root.join("child-env").display(),
            fixture.display()
        ),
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
    let child_environment = std::fs::read(root.join("child-env")).ok().map(|bytes| {
        bytes
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                let text = String::from_utf8_lossy(entry);
                let (name, value) = text.split_once('=').unwrap();
                (name.to_owned(), value.to_owned())
            })
            .collect()
    });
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

/// Variables the test runner itself sets: present in an inheriting child only.
fn runner_ambient(environment: &[(String, String)]) -> bool {
    environment
        .iter()
        .any(|(name, _)| name.starts_with("NEXTEST") || name.starts_with("CARGO"))
}

#[tokio::test]
async fn with_accounts_the_boot_worker_runs_cleared_under_the_owners_profile() {
    let profile = claude_profile(3, owner());
    let boot = boot(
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
        !runner_ambient(environment),
        "the child environment was not cleared"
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
    assert_eq!(value(environment, "CLAUDE_CONFIG_DIR"), None);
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
    let endpoint = boot
        .client
        .list_endpoints()
        .await
        .unwrap()
        .endpoints
        .into_iter()
        .find(|endpoint| String::from(endpoint.endpoint.endpoint_id.clone()) == "claude-local")
        .unwrap()
        .endpoint;
    collaboration_protocol::ConversationCreateRequest {
        session_kind: None,
        operation_id: collaboration_protocol::OperationId::generate(),
        endpoint,
        generation: None,
        working_directory: boot.root.to_str().unwrap().to_owned().try_into().unwrap(),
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
    let created = crate::provider_conversation_submission::create_provider_conversation(
        &boot.client,
        claude_create_request(boot, creator).await,
    )
    .await
    .unwrap();
    // A create that did not settle names no session; the unwrap fails the test.
    let target = match created {
        collaboration_protocol::ConversationCreateOutcome::Created { target, .. }
        | collaboration_protocol::ConversationCreateOutcome::CreatedWithoutSettings {
            target,
            ..
        } => Some(target),
        collaboration_protocol::ConversationCreateOutcome::Pending { .. } => None,
    }
    .unwrap();
    let accounts = boot.runtime.harness_accounts().unwrap();
    let session = SessionRef {
        machine_id: accounts.enrolled_machine_for_test().clone(),
        session_id: String::from(target.session_id.clone()).parse().unwrap(),
    };
    (target, session)
}

fn claude_scope(boot: &Boot, owner: &PersonId) -> ExhaustionScope {
    ExhaustionScope {
        harness: AccountHarnessKind::Claude,
        machine_id: boot
            .runtime
            .harness_accounts()
            .unwrap()
            .enrolled_machine_for_test()
            .clone(),
        eligibility: CredentialClass::Personal {
            owner_person_id: owner.clone(),
        },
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

#[path = "boot_retirement_case.rs"]
mod boot_retirement_case;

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
    .is_ok()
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

#[path = "profile_exhaustion_cases.rs"]
mod profile_exhaustion_cases;
pub(super) use profile_exhaustion_cases::prompts_to;
