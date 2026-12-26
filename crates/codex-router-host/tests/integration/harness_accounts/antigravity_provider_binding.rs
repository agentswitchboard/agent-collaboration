//! Managed Antigravity through Host startup, native probes and ACP initialization.
pub(super) use super::claude_startup::owner;
use super::{claude_startup::HostHome, *};
use antigravity_account_adapter::RuntimeState;
use codex_router_host::{ExternalProviderLaunchBinding, ExternalProviderStartup};
use collaboration_client::CollaborationClient;
use collaboration_protocol::{EndpointAvailability, ObservationTimestamp};
use std::path::Path;
use switchboard_account_store::AccountStore;

/// Which fixture agent the wrapper starts.
#[derive(Clone, Copy)]
pub(super) enum Agent {
    Starts,
    /// Serves sessions and keeps them in the account folder.
    KeepsSessions,
    FailsToInitialize,
    Missing,
}

pub(super) struct Boot {
    home: HostHome,
    pub(super) root: PathBuf,
    pub(super) client: CollaborationClient,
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

pub(super) fn antigravity_profile(seed: u8, owner: PersonId) -> AccountProfile {
    AccountProfile {
        profile_id: key(seed),
        label: ProfileLabel::try_from(format!("antigravity-{seed}")).unwrap(),
        harness: AccountHarnessKind::Antigravity,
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

/// Record both the CLI probe and worker inputs before running the fixture agent.
fn recording_agent(root: &Path, agent: Agent) -> PathBuf {
    let fixture = root.join("fixture-agent.ts");
    let mode = match agent {
        Agent::Starts => Some("startup"),
        Agent::FailsToInitialize => Some("failure"),
        Agent::KeepsSessions => None,
        Agent::Missing => return root.join("absent-agy"),
    };
    if let Some(mode) = mode {
        node_test_fixture::write_node_fixture(
            &fixture,
            "host-composition-agent.ts",
            &serde_json::json!({ "mode": mode }),
        )
        .unwrap();
    } else {
        super::claude_startup::account_session_agent(&fixture);
    }
    let wrapper = root.join("agy");
    let mut names = CANARIES.map(|(name, _)| name).to_vec();
    names.extend(RETAINED.map(|(name, _)| name));
    names.extend(["HOME", "PATH", "AGY_CLI_FORCE_FILE_TOKEN_STORAGE"]);
    let record = environment_recorder(&root.join("child-env"), &names);
    let record_probe = environment_recorder(&root.join("probe-env"), &names);
    std::fs::write(
        &wrapper,
        format!(
            r#"#!/bin/sh
if [ "$1 $2" = "login --status" ]; then
    printf '%s\n' "$0" "$@" > '{root}/probe'
    {record_probe}
    echo "Signed in as synthetic-user (Google OAuth)"
    exit 0
fi
printf '%s\n' "$0" "$@" > '{root}/arguments'
{record}
exec '{fixture}' "$@"
"#,
            root = root.display(),
            fixture = fixture.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
    wrapper
}

async fn antigravity_availability(client: &CollaborationClient) -> EndpointAvailability {
    client
        .list_endpoints()
        .await
        .unwrap()
        .endpoints
        .into_iter()
        .find(|endpoint| String::from(endpoint.endpoint.endpoint_id.clone()) == "antigravity-local")
        .unwrap()
        .availability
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
    let root = home.root.clone();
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
    let source = root.join(".gemini");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("GEMINI.md"), "fixture instructions").unwrap();
    let path = recording_agent(&root, agent);
    let mut binding = ExternalProviderLaunchBinding::antigravity(
        PathBuf::from(path.file_name().unwrap()),
        vec!["--legacy".to_owned()],
    )
    .unwrap();
    binding.launch.environment = vec![
        (
            "PATH".into(),
            format!("{}:{}", root.display(), std::env::var("PATH").unwrap()),
        ),
        ("GEMINI_API_KEY".into(), "configured-canary".into()),
        ("GOOGLE_GEMINI_BASE_URL".into(), "configured-canary".into()),
        ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".into(), "0".into()),
    ];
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
        home.clock.clone(),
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
    let client = CollaborationClient::connect(service.path(), "antigravity-startup", "1")
        .await
        .unwrap();
    let available = matches!(
        antigravity_availability(&client).await,
        EndpointAvailability::Available { .. }
    );
    let child_environment = recorded_environment(&root.join("child-env"));
    Boot {
        home,
        root,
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

const CHILD_MARKER: &str = "HOST_ANTIGRAVITY_AMBIENT_CHILD";
const CANARIES: [(&str, &str); 7] = [
    ("GEMINI_API_KEY", "AIza-ambient-canary"),
    ("GOOGLE_API_KEY", "AIza-google-canary"),
    ("GOOGLE_GEMINI_BASE_URL", "http://127.0.0.1:9"),
    ("GOOGLE_GENAI_USE_VERTEXAI", "1"),
    ("GOOGLE_VERTEX_BASE_URL", "http://127.0.0.1:9"),
    ("CODEX_ROUTER_TOKEN", "ambient-router"),
    ("GEMINI_HOME", "/sibling"),
];
const RETAINED: [(&str, &str); 7] = [
    ("SSH_AUTH_SOCK", "/fixture/agent"),
    ("LANG", "C"),
    ("MISE_FIXTURE", "fixture"),
    (
        "GOOGLE_APPLICATION_CREDENTIALS",
        "/home/user/adc-canary.json",
    ),
    ("GOOGLE_CLOUD_PROJECT", "ambient-project-canary"),
    ("VERTEX_PROJECT", "ambient-vertex-canary"),
    ("VERTEX_LOCATION", "ambient-location-canary"),
];

#[test]
fn ambient_google_credentials_never_reach_an_applied_antigravity_child() {
    let (_, module) = module_path!().split_once("::").unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &format!("{module}::ambient_launch_child"),
            "--nocapture",
        ])
        .env(CHILD_MARKER, "1")
        .envs(CANARIES)
        .envs(RETAINED)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    crate::assert_one_child_test_passed(&output.stdout);
    assert!(String::from_utf8_lossy(&output.stdout).contains("HOST-ANTIGRAVITY-AMBIENT-CHILD-OK"));
}

#[tokio::test]
async fn ambient_launch_child() {
    if std::env::var_os(CHILD_MARKER).is_none() {
        return;
    }
    for (name, value) in CANARIES {
        assert_eq!(
            std::env::var(name).unwrap(),
            value,
            "the child must hold {name}"
        );
    }

    let profile = antigravity_profile(3, owner());
    let boot = boot(
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::Starts,
    )
    .await;
    assert!(boot.available);
    let child = boot.child_environment.as_deref().unwrap();
    let probe_environment = recorded_environment(&boot.root.join("probe-env")).unwrap();
    for environment in [child, probe_environment.as_slice()] {
        for (name, _) in CANARIES {
            assert!(value(environment, name).is_none(), "{name} leaked");
        }
        for (name, expected) in RETAINED {
            assert_eq!(value(environment, name), Some(expected), "{name} dropped");
        }
        assert_eq!(
            value(environment, "AGY_CLI_FORCE_FILE_TOKEN_STORAGE"),
            Some("1")
        );
    }
    let inherited_path = std::env::var("PATH").unwrap();
    assert_eq!(
        value(&probe_environment, "PATH"),
        Some(inherited_path.as_str())
    );
    let configured_path = format!("{}:{inherited_path}", boot.root.display());
    assert_eq!(value(child, "PATH"), Some(configured_path.as_str()));
    let executable = boot.root.join("agy");
    let profile_root = boot
        .root
        .join("accounts/antigravity")
        .join(String::from(profile.profile_id));
    assert_eq!(
        value(child, "HOME"),
        Some(std::env::var("HOME").unwrap().as_str())
    );
    assert_eq!(
        value(&probe_environment, "HOME"),
        profile_root.join(".probe-home").to_str()
    );
    let gemini = profile_root.join("gemini");
    assert!(!profile_root.join("home").exists());
    assert!(gemini.join("config/.migrated").is_file());
    assert_eq!(
        std::fs::read_link(gemini.join("GEMINI.md")).unwrap(),
        boot.root.join(".gemini/GEMINI.md")
    );
    let probe = std::fs::read_to_string(boot.root.join("probe")).unwrap();
    assert_eq!(
        probe.lines().collect::<Vec<_>>(),
        [executable.to_str().unwrap(), "login", "--status"]
    );
    let arguments = std::fs::read_to_string(boot.root.join("arguments")).unwrap();
    assert_eq!(
        arguments.lines().collect::<Vec<_>>(),
        [
            executable.to_str().unwrap(),
            "acp",
            "--gemini-dir",
            gemini.to_str().unwrap(),
            "--app-data-dir",
            "app-data"
        ]
    );
    let accounts = boot.runtime.harness_accounts().unwrap();
    assert!(matches!(
        accounts.antigravity_door_state(profile.profile_id).unwrap(),
        Some(antigravity_account_adapter::RuntimeState::Ready { .. })
    ));
    boot.runtime.shutdown().await.unwrap();
    println!("HOST-ANTIGRAVITY-AMBIENT-CHILD-OK");
}

#[tokio::test]
async fn retiring_the_boot_worker_invalidates_its_confirmed_epoch() {
    let profile = antigravity_profile(3, owner());
    let boot = boot(
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::Starts,
    )
    .await;
    assert!(boot.available);
    let accounts = boot.runtime.harness_accounts().unwrap();
    let Some(RuntimeState::Ready { epoch }) =
        accounts.antigravity_door_state(profile.profile_id).unwrap()
    else {
        panic!("the boot worker never confirmed its epoch");
    };
    let client =
        CollaborationClient::connect(boot.home.service.path(), "antigravity-retirement", "1")
            .await
            .unwrap();

    // Stop the worker while the Host can still publish retirement and report door state.
    boot.runtime
        .provider_supervisor_for_test()
        .unwrap()
        .shutdown()
        .await
        .unwrap();
    wait_for_account_state(
        "the Host to publish the Antigravity worker's retirement",
        async || {
            let EndpointAvailability::Unavailable { reason, .. } =
                antigravity_availability(&client).await
            else {
                return false;
            };
            assert_eq!(String::from(reason), "provider process retired");
            true
        },
    )
    .await;
    let retired = accounts.antigravity_door_state(profile.profile_id).unwrap();
    boot.runtime.shutdown().await.unwrap();
    assert!(
        matches!(retired, Some(RuntimeState::Unhealthy { last_epoch, .. }) if last_epoch == epoch),
        "retirement did not invalidate confirmed epoch {epoch:?}: {retired:?}"
    );
}

#[tokio::test]
async fn a_worker_that_fails_to_initialize_backs_its_account_door_off() {
    let profile = antigravity_profile(3, owner());
    let boot = boot(
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::FailsToInitialize,
    )
    .await;
    assert!(!boot.available);
    let environment = boot.child_environment.as_deref().unwrap();
    assert_eq!(value(environment, "GEMINI_API_KEY"), None);
    let accounts = boot.runtime.harness_accounts().unwrap();
    assert!(matches!(
        accounts.antigravity_door_state(profile.profile_id).unwrap(),
        Some(antigravity_account_adapter::RuntimeState::Unhealthy { .. })
    ));
    boot.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn without_a_usable_owner_profile_antigravity_is_unavailable_and_never_launched() {
    let someone_else: PersonId = String::from(key(9)).parse().unwrap();
    let cases: [(&str, Vec<AccountProfile>, Option<PersonId>); 3] = [
        ("missing", Vec::new(), Some(owner())),
        (
            "wrong person",
            vec![antigravity_profile(3, someone_else)],
            Some(owner()),
        ),
        ("no owner", vec![antigravity_profile(3, owner())], None),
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
                accounts.antigravity_door_state(profile.profile_id).unwrap(),
                None,
                "{case}"
            );
        }
        boot.runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn a_missing_relative_executable_never_falls_back_to_legacy() {
    let profile = antigravity_profile(3, owner());
    let boot = boot(
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::Missing,
    )
    .await;
    assert!(!boot.available);
    assert!(boot.child_environment.is_none());
    assert_eq!(
        boot.runtime
            .harness_accounts()
            .unwrap()
            .antigravity_door_state(profile.profile_id)
            .unwrap(),
        None
    );
    boot.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_codex_endpoint_cannot_take_an_antigravity_pin() {
    let mut f = Fixture::new().await;
    f.scope.harness = AccountHarnessKind::Antigravity;
    let runtime = f.runtime(Arc::new(Events::default())).await;
    runtime
        .controller()
        .store()
        .save_profile(&f.profile(3))
        .await
        .unwrap();
    let session = f.record_on("codex-local", "wrong-endpoint", None).await;
    let sessions = [session.clone()];
    let request = f.request(&sessions);
    for result in [
        runtime
            .select_and_pin_antigravity_session(&request, &session, None)
            .await,
        runtime
            .restore_pinned_antigravity_session(&request, &session)
            .await,
    ] {
        assert!(matches!(
            result,
            Err(codex_router_host::HarnessAccountsError::Controller(
                ControllerError::Port(AdapterPortError::NotSupported)
            ))
        ));
    }
    assert_eq!(f.pins.pinned_profile(&session).await.unwrap(), None);
}
