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
enum Agent {
    Starts,
    FailsToInitialize,
    /// Serves sessions; every prompt reports a rejected five-hour limit that
    /// resets at `RATE_LIMIT_RESET_SECONDS`.
    RejectsUsage,
}

/// The reset the usage agent reports: 201 s, 200.9 s after the fixture clock's start.
const RATE_LIMIT_RESET_SECONDS: i64 = 201;

struct Boot {
    _root: tempfile::TempDir,
    _service: tempfile::TempDir,
    root: PathBuf,
    clock: Arc<ManualClock>,
    client: collaboration_client::CollaborationClient,
    runtime: CollaborationRuntime,
    available: bool,
    /// The environment the launched child saw, if a child was launched.
    child_environment: Option<Vec<(String, String)>>,
}

fn owner() -> PersonId {
    String::from(key(2)).parse().unwrap()
}

fn claude_profile(seed: u8, owner: PersonId) -> AccountProfile {
    AccountProfile {
        profile_id: key(seed),
        label: ProfileLabel::try_from(format!("claude-{seed}")).unwrap(),
        harness: AccountHarnessKind::Claude,
        credential: CredentialClass::Personal {
            owner_person_id: owner,
        },
        admin_status: ProfileAdminStatus::Enabled,
        home: ProfileHomeKind::ManagedIsolated,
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
    std::fs::create_dir(&directory).unwrap();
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

async fn boot(
    accounts: bool,
    profiles: &[AccountProfile],
    host_owner: Option<PersonId>,
    agent: Agent,
) -> Boot {
    let (root_dir, _) = isolated();
    let root = root_dir.path().canonicalize().unwrap();
    let (service, _) = isolated();
    if !profiles.is_empty() {
        let store = AccountStore::open(&root.join(HARNESS_ACCOUNTS_DATABASE))
            .await
            .unwrap();
        for profile in profiles {
            store.save_profile(profile).await.unwrap();
        }
        store.close().await.unwrap();
    }
    let clock = clock();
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
        _root: root_dir,
        _service: service,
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

fn human() -> collaboration_protocol::ProviderIdentity {
    collaboration_protocol::ProviderIdentity::try_human("owner".into()).unwrap()
}

/// A real Claude session on the boot worker, created through the collaboration API.
async fn create_claude_session(boot: &Boot) -> (collaboration_protocol::SessionRef, SessionRef) {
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
    let created = crate::provider_conversation_submission::create_provider_conversation(
        &boot.client,
        collaboration_protocol::ConversationCreateRequest {
            operation_id: collaboration_protocol::OperationId::generate(),
            endpoint,
            generation: None,
            working_directory: boot.root.to_str().unwrap().to_owned().try_into().unwrap(),
            created_by: human(),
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
        },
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
    let scope = claude_scope(&boot, &owner());
    let owner = owner();
    let active = [session.clone()];
    let request = PoolRequest {
        scope: &scope,
        requester: &owner,
        limit_id: None,
        active_sessions: &active,
    };
    let (id, spec, guard) = accounts
        .select_and_pin_claude_session(&request, &session, None)
        .await
        .unwrap();
    assert_eq!((id, spec.epoch), (profile.profile_id, epoch));
    accounts.confirm_claude_launch(&session, &spec).unwrap();
    accounts
        .validate_claude_prompt_dispatch(&session, id, epoch)
        .unwrap();
    drop(guard);

    // Stop the worker while the Host can still publish its retirement.
    boot.runtime
        .provider_supervisor_for_test()
        .unwrap()
        .shutdown()
        .await
        .unwrap();
    let mut retired = false;
    for _ in 0..256 {
        if claude_endpoint_retired(&boot).await {
            retired = true;
            break;
        }
    }
    assert!(
        retired,
        "the Host never published the Claude worker's retirement"
    );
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

/// A rate-limit rejection the worker reports during a real turn reaches the
/// account controller on its own: the next new session fails over to the other
/// profile, and the rejected profile serves again from its reset instant.
#[tokio::test]
async fn a_reported_rate_limit_fails_new_sessions_over_and_recovers_at_its_reset() {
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
    assert!(matches!(
        accounts.claude_door_state(first.profile_id).unwrap(),
        Some(claude_account_adapter::RuntimeState::Ready { .. })
    ));
    let (prompted, _) = create_claude_session(&boot).await;
    let (_, failover) = create_claude_session(&boot).await;
    let (_, recovery) = create_claude_session(&boot).await;
    crate::provider_conversation_submission::submit_provider_prompt(
        &boot.client,
        collaboration_protocol::ConversationPromptRequest {
            operation_id: collaboration_protocol::OperationId::generate(),
            target: prompted,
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
    .unwrap();
    // The report travels from the worker through the hub to the controller on its
    // own task; nothing here calls the rate-limit entry point.
    let mut blocked = false;
    for _ in 0..10_000 {
        if accounts
            .controller()
            .quota_health(first.profile_id)
            .unwrap()
            .is_some_and(|health| health.ordinary_usage_allowed == Some(false))
        {
            blocked = true;
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(
        blocked,
        "the worker's rate-limit report never reached the controller"
    );
    let scope = claude_scope(&boot, &owner());
    let owner = owner();
    let active = [failover.clone(), recovery.clone()];
    let request = PoolRequest {
        scope: &scope,
        requester: &owner,
        limit_id: None,
        active_sessions: &active,
    };
    let (chosen, _, _guard) = accounts
        .select_and_pin_claude_session(&request, &failover, None)
        .await
        .unwrap();
    assert_eq!(chosen, second.profile_id);
    // From the reset instant the first profile serves again; with the second
    // disabled, a new session lands on it.
    let reset_ms = RATE_LIMIT_RESET_SECONDS * 1000;
    let now_ms = boot.clock.utc_now().timestamp_millis();
    boot.clock
        .advance(Duration::from_millis(
            u64::try_from(reset_ms - now_ms).unwrap(),
        ))
        .unwrap();
    accounts
        .controller()
        .set_admin_status(second.profile_id, ProfileAdminStatus::Disabled)
        .await
        .unwrap();
    let (recovered, _, _guard) = accounts
        .select_and_pin_claude_session(&request, &recovery, None)
        .await
        .unwrap();
    assert_eq!(recovered, first.profile_id);
    boot.runtime.shutdown().await.unwrap();
}
