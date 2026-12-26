//! Opens a Claude or Antigravity endpoint of managed accounts. No account has to be signed
//! in: the program runs once in an empty home to tell what it can do, and every worker
//! starts under an account when a session needs it.
use super::{
    antigravity_startup, collaboration_mcp_route, provider_capabilities,
    provider_startup_failure_reason,
};
use crate::{
    ExternalProviderLaunch, ExternalProviderLaunchBinding, HarnessAccountsRuntime,
    antigravity_managed_workers::AntigravityProgram,
    built_in_provider_profile::built_in_provider_profile,
    capability_home::CapabilityHome,
    claude_account_startup::ClaudeUsageFeed,
    claude_managed_workers::{ClaudeProgram, older_claude_sessions, qualified},
    external_provider_supervisor::{ManagedEndpointBoot, OlderSessionsBoot},
    harness_accounts_managed::ManagedHarnessAccounts,
    harness_accounts_startup::harness_launch_ambient,
    managed_worker_start::{ManagedWorkers, WorkerTemplate},
};
use acp_client_runtime::{INITIALIZE_TIMEOUT, ProviderBehavior, StartWait};
use collaboration_protocol::ProviderKind;
use std::sync::Arc;
use switchboard_account_contracts::AccountHarnessKind;
use switchboard_session_events::ProviderSessionEventHub;
use tokio_util::sync::CancellationToken;
use workspace_ids::PersonId;

/// Why an endpoint could not open, and what repairs it.
pub(super) struct EndpointRefusal {
    pub(super) reason: String,
    pub(super) fix: &'static str,
}

pub(super) struct OpenedManagedEndpoint {
    pub(super) boot: ManagedEndpointBoot,
    pub(super) usage: Option<ClaudeUsageFeed>,
    pub(super) admission: acp_client_runtime::ExternalProviderAdmission,
    pub(super) auto_realization: collaboration_protocol::ProviderAutoRealization,
}

/// The endpoint's own inputs, the same for the program that tells its capabilities and
/// for every worker.
pub(super) struct ManagedEndpointInputs<'a> {
    pub(super) binding: &'a ExternalProviderLaunchBinding,
    pub(super) accounts: &'a Arc<HarnessAccountsRuntime>,
    pub(super) owner: Option<&'a PersonId>,
    pub(super) servers: Vec<acp_client_runtime::McpHttpServer>,
    pub(super) hub: Arc<ProviderSessionEventHub>,
    pub(super) hub_endpoint: message_board::SessionEndpointRef,
    pub(super) clock: Arc<dyn router_clock::RuntimeClock>,
}

pub(super) async fn open_managed_endpoint(
    inputs: ManagedEndpointInputs<'_>,
) -> Result<OpenedManagedEndpoint, EndpointRefusal> {
    let ManagedEndpointInputs {
        binding,
        accounts,
        owner,
        servers,
        hub,
        hub_endpoint,
        clock,
    } = inputs;
    let provider = binding.provider;
    let profile = built_in_provider_profile(provider);
    let owner = owner.cloned().ok_or(EndpointRefusal {
        reason: "this Mac's enrollment names no owner for managed accounts".to_owned(),
        fix: "Enroll this Mac, then restart the Host",
    })?;
    let mut launch = binding.launch.clone();
    launch.persistence_target = profile.persistence_target;
    let mut older_claude = None;
    match provider {
        ProviderKind::ClaudeCode => {
            let mut older =
                crate::claude_provider_launch_environment::take_older_session_launch(&mut launch);
            if let Ok(older) = &mut older {
                older.persistence_target = profile.persistence_target;
            }
            older_claude = Some(older);
        }
        ProviderKind::Antigravity => {
            launch.executable = super::antigravity_executable::resolve_executable(&launch).ok_or(
                EndpointRefusal {
                    reason: "Antigravity executable unavailable".to_owned(),
                    fix: "Check the configured Antigravity executable, then restart the Host",
                },
            )?;
            // The account checks and every worker run the same executable.
            accounts
                .antigravity
                .adapter()
                .bind_provider_executable(launch.executable.clone())
                .map_err(|error| EndpointRefusal {
                    reason: error.to_string(),
                    fix: "Restart the Host",
                })?;
        }
        ProviderKind::Cursor => {
            return Err(EndpointRefusal {
                reason: "Cursor has no managed endpoint".to_owned(),
                fix: "Restart the Host",
            });
        }
    }
    let template = WorkerTemplate {
        provider,
        launch,
        servers,
        hub: hub.clone(),
        hub_endpoint,
        clock: clock.clone(),
        endpoint_id: String::from(binding.endpoint_id.clone()),
    };
    let (admission, auto) = learn_capabilities(&template, accounts)
        .await
        .map_err(|reason| EndpointRefusal {
            reason,
            fix: profile.install_fix,
        })?;
    let retired = CancellationToken::new();
    let machine = accounts.pins.machine.clone();
    let (boot, usage) = if let Some(older) = older_claude {
        let usage = ClaudeUsageFeed::install(
            accounts,
            owner.clone(),
            &hub,
            String::from(binding.endpoint_id.clone()),
        );
        let boot = ManagedEndpointBoot {
            harness: AccountHarnessKind::Claude,
            older: older_claude_sessions(&template, older),
            clock: clock.clone(),
            accounts: Arc::new(ManagedHarnessAccounts::new(
                accounts.clone(),
                accounts.claude.clone(),
                owner.clone(),
                clock,
            )),
            fences: accounts.claude.fences(),
            plugins: Some(crate::claude_workspace_plugins::ClaudeWorkspacePlugins {
                coordinator: accounts.claude.clone(),
                pins: accounts.pins.clone(),
            }),
            starter: Arc::new(ManagedWorkers {
                accounts: accounts.clone(),
                program: ClaudeProgram {
                    accounts: accounts.clone(),
                    owner,
                },
                template,
            }),
            machine,
            login_changes: accounts.claude_login_changes.clone(),
            retired,
        };
        (boot, usage)
    } else {
        let boot = ManagedEndpointBoot {
            harness: AccountHarnessKind::Antigravity,
            older: OlderSessionsBoot::Antigravity(antigravity_startup::older_account_opener(
                binding, &template,
            )),
            clock: clock.clone(),
            accounts: Arc::new(ManagedHarnessAccounts::new(
                accounts.clone(),
                accounts.antigravity.clone(),
                owner.clone(),
                clock,
            )),
            fences: accounts.antigravity.fences(),
            plugins: None,
            starter: Arc::new(ManagedWorkers {
                accounts: accounts.clone(),
                program: AntigravityProgram {
                    accounts: accounts.clone(),
                    owner,
                },
                template,
            }),
            machine,
            login_changes: accounts.antigravity_login_changes.clone(),
            retired,
        };
        (boot, None)
    };
    Ok(OpenedManagedEndpoint {
        boot,
        usage,
        admission,
        auto_realization: crate::provider_operation_settlement::provider_auto_realization(auto),
    })
}

/// Run the program once in an empty home without an account, and take what it can do. It
/// never becomes a worker. The Host waits for it before it serves, so it keeps the
/// handshake limit; a program slower than that leaves the endpoint unavailable, as today.
async fn learn_capabilities(
    template: &WorkerTemplate,
    accounts: &HarnessAccountsRuntime,
) -> Result<
    (
        acp_client_runtime::ExternalProviderAdmission,
        acp_client_runtime::AutoRealization,
    ),
    String,
> {
    let harness = if template.provider == ProviderKind::ClaudeCode {
        "claude"
    } else {
        "antigravity"
    };
    let home =
        CapabilityHome::create(&accounts.root, harness).map_err(|error| error.to_string())?;
    let (launch, behavior) = signed_out(template, &home).await?;
    let executable = launch.executable.display().to_string();
    let auto = behavior.auto_permission_mode().realization;
    let runtime = template
        .run(launch, behavior, StartWait::AtMost(INITIALIZE_TIMEOUT))
        .await
        .map_err(|error| provider_startup_failure_reason(&executable, &error))?;
    let admission = runtime.admission().clone();
    // The program is gone before its home is deleted.
    let _stopped = crate::HarnessConnection::shutdown(&runtime).await;
    drop(home);
    Ok((admission, auto))
}

async fn signed_out(
    template: &WorkerTemplate,
    home: &CapabilityHome,
) -> Result<(ExternalProviderLaunch, Arc<dyn ProviderBehavior>), String> {
    let mut launch = template.launch.clone();
    let ambient = harness_launch_ambient();
    launch.env_policy = acp_client_runtime::LaunchEnvPolicy::ClearAndAllowlist;
    if template.provider == ProviderKind::ClaudeCode {
        launch.environment = claude_account_adapter::signed_out_environment(
            home.path(),
            &launch.environment,
            &ambient,
        )
        .map_err(|error| error.to_string())?;
        return Ok(qualified(launch, template.clock.as_ref()).await);
    }
    let signed_out =
        antigravity_account_adapter::signed_out_launch(home.path(), &launch.environment, &ambient)
            .map_err(|error| error.to_string())?;
    launch.arguments = signed_out.arguments;
    launch.environment = signed_out.environment;
    Ok((
        launch,
        Arc::new(acp_provider_adapters::AntigravityAcpBehavior::default()),
    ))
}

/// The capabilities an endpoint publishes for what its program told.
pub(super) fn published_capabilities(
    admission: &acp_client_runtime::ExternalProviderAdmission,
    has_stdio_bridge: bool,
) -> std::io::Result<collaboration_protocol::ProviderCapabilities> {
    provider_capabilities(
        admission.supports_load,
        collaboration_mcp_route(admission.supports_mcp_http, has_stdio_bridge),
    )
}
