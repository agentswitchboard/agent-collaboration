//! The Host's boot Claude worker with accounts on and off, through real provider
//! startup: with accounts on it runs only under the owner's managed profile, in a
//! cleared environment, and its door is ready only after the worker initialized.
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use codex_router_host::{ExternalProviderLaunchBinding, ExternalProviderStartup};
use collaboration_protocol::{EndpointAvailability, ObservationTimestamp};
use std::path::Path;
use switchboard_account_store::AccountStore;

/// Which fixture agent the wrapper starts.
#[derive(Clone, Copy)]
enum Agent {
    Starts,
    FailsToInitialize,
}

struct Boot {
    _root: tempfile::TempDir,
    _service: tempfile::TempDir,
    root: PathBuf,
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
        principal_slot_id: None,
    }
}

/// A provider executable that records its whole environment, then becomes the agent.
fn recording_agent(root: &Path, agent: Agent) -> PathBuf {
    let fixture = root.join("fixture-agent.ts");
    let mode = match agent {
        Agent::Starts => "startup",
        Agent::FailsToInitialize => "failure",
    };
    node_test_fixture::write_node_fixture(
        &fixture,
        "host-composition-agent.ts",
        &serde_json::json!({ "mode": mode }),
    )
    .unwrap();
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
    let mut binding =
        ExternalProviderLaunchBinding::claude(recording_agent(&root, agent), Vec::new()).unwrap();
    codex_router_test_support::global_claude_fixture::declare_global_claude_fixture(
        &root,
        &mut binding.launch.environment,
    )
    .unwrap();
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
        clock(),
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
