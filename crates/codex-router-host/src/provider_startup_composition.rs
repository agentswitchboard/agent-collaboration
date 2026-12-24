//! Isolated provider admission and endpoint publication for one Host start.
#[path = "antigravity_account_startup.rs"]
mod antigravity_account_startup;
#[path = "antigravity_startup.rs"]
mod antigravity_startup;
use crate::built_in_provider_profile::built_in_provider_profile;
use crate::external_provider_supervisor::ProfileLaunch;
use crate::{ExternalProviderLaunchBinding, ExternalProviderRuntime, ExternalProviderSupervisor};
use antigravity_account_startup::{PendingAntigravityDoor, RetiringAntigravityDoor};
#[cfg(test)]
pub(crate) use antigravity_startup::start_profiles as start_fixture_profiles;
use collaboration_protocol::{
    ChannelDescription, CodexGeneration, EndpointAvailability, EndpointDescription, EndpointId,
    EndpointRef, GenerationNumber, NonEmptyText, ObservationTimestamp, ProviderBindingId,
    ProviderBindingIdentity, ProviderCapabilities, ProviderCapability, ProviderCapabilityEvidence,
    ProviderCapabilityName, ProviderCapabilityStatus, ProviderKind, ProviderRuntimeIdentity,
    ProviderTransport, UuidIdentity,
};
use collaboration_runtime::new_service_uuid;
use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};
use switchboard_session_events::ProviderSessionEventHub;
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug, Eq, PartialEq)]
#[cfg_attr(
    any(test, feature = "test-support"),
    expect(
        clippy::large_enum_variant,
        reason = "One launch descriptor per configured provider exists only during startup; fixture_principal pushes Launch over the variant threshold under test/test-support"
    )
)]
pub enum ExternalProviderStartup {
    Launch(ExternalProviderLaunchBinding),
    Unavailable {
        provider: ProviderKind,
        reason: NonEmptyText,
        fix: NonEmptyText,
    },
}

fn resolve_account_executable(
    executable: &Path,
    search_path: Option<&OsStr>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    if executable.is_absolute() {
        return Some(executable.to_owned());
    }
    let mut directories = search_path
        .into_iter()
        .flat_map(std::env::split_paths)
        .filter(|dir| dir.is_absolute())
        .collect::<Vec<_>>();
    if let Some(local) = home
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(".local/bin"))
        && !directories.contains(&local)
    {
        directories.push(local);
    }
    directories
        .into_iter()
        .map(|dir| dir.join(executable))
        .find(|path| {
            path.metadata()
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
}

/// Account sign-in probes run the executables the boot Claude and Cursor workers
/// bind. A managed Cursor binding first resolves its executable, or becomes
/// unavailable when it cannot.
pub(crate) fn resolve_account_cli_paths(
    providers: &mut [ExternalProviderStartup],
) -> io::Result<crate::HarnessCliPaths> {
    let mut cli = crate::HarnessCliPaths::default();
    for provider in providers {
        provider.resolve_managed_cursor()?;
        let ExternalProviderStartup::Launch(binding) = provider else {
            continue;
        };
        match binding.provider {
            ProviderKind::ClaudeCode => {
                cli.claude = crate::global_claude_executable::resolve_bound_claude_executable(
                    &binding.launch.environment,
                );
            }
            ProviderKind::Cursor => cli.cursor = Some(binding.launch.executable.clone()),
            ProviderKind::Antigravity => {}
        }
    }
    Ok(cli)
}

impl ExternalProviderStartup {
    /// Resolve before the CLI probe clears its environment. The account registry
    /// and ACP launch then share the same absolute executable.
    pub(crate) fn resolve_managed_cursor(&mut self) -> io::Result<()> {
        let Self::Launch(binding) = self else {
            return Ok(());
        };
        if binding.provider != ProviderKind::Cursor || binding.launch.executable.is_absolute() {
            return Ok(());
        }
        let launch = &mut binding.launch;
        let path = launch
            .environment
            .iter()
            .rev()
            .find(|(key, _)| key == "PATH")
            .map(|(_, value)| std::ffi::OsString::from(value))
            .or_else(|| std::env::var_os("PATH"));
        match resolve_account_executable(
            &launch.executable,
            path.as_deref(),
            std::env::home_dir().as_deref(),
        ) {
            Some(executable) => launch.executable = executable,
            None => {
                *self = Self::Unavailable {
                    provider: ProviderKind::Cursor,
                    reason: text(&format!(
                        "Cursor executable '{}' was not found on PATH",
                        launch.executable.display()
                    ))?,
                    fix: text(built_in_provider_profile(ProviderKind::Cursor).install_fix)?,
                };
            }
        }
        Ok(())
    }

    /// A launch that starts its auto sessions with these work roots (D1 R18);
    /// an unavailable provider is unchanged.
    #[must_use]
    pub fn with_work_roots(self, work_roots: &[std::path::PathBuf]) -> Self {
        match self {
            Self::Launch(binding) => Self::Launch(binding.with_work_roots(work_roots.to_vec())),
            unavailable @ Self::Unavailable { .. } => unavailable,
        }
    }

    pub fn unavailable(
        provider: ProviderKind,
        reason: String,
        fix: String,
    ) -> Result<Self, &'static str> {
        Ok(Self::Unavailable {
            provider,
            reason: NonEmptyText::try_from(reason)?,
            fix: NonEmptyText::try_from(fix)?,
        })
    }
}

#[derive(Clone)]
struct CursorStartupDoor {
    accounts: std::sync::Weak<crate::HarnessAccountsRuntime>,
    profile: switchboard_account_contracts::AccountProfileId,
    epoch: switchboard_account_contracts::DoorEpoch,
}

/// What retires with a provider process: the signal that it has gone, and the
/// account door each managed harness started it under.
pub(crate) struct ProviderRetirement {
    signal: CancellationToken,
    cursor_door: Option<CursorStartupDoor>,
    antigravity_door: Option<RetiringAntigravityDoor>,
    /// The managed Claude endpoint's usage feed.
    claude_usage: Option<crate::claude_account_startup::ClaudeUsageFeed>,
}

pub(crate) struct ProviderStartupComposition {
    pub supervisor: Option<Arc<ExternalProviderSupervisor>>,
    pub hub: Option<Arc<ProviderSessionEventHub>>,
    pub endpoints: Vec<EndpointDescription>,
    pub retirements: Vec<(ProviderRetirement, EndpointDescription)>,
    /// Started keep-warm endpoints and any local fallback setting.
    pub cache_warm_endpoints: Vec<(ProviderKind, EndpointRef, Option<crate::CacheWarmSetting>)>,
}

#[expect(
    clippy::too_many_arguments,
    reason = "Provider startup uses the Host's identity, endpoints, and runtime clock."
)]
pub(crate) async fn compose_provider_startup(
    configured: Vec<ExternalProviderStartup>,
    harness_accounts: Option<Arc<crate::HarnessAccountsRuntime>>,
    account_owner: Option<workspace_ids::PersonId>,
    session_log: Arc<switchboard_session_events::SessionLogWriter>,
    store: Option<Arc<Mutex<ProviderOperationStore>>>,
    service_id: &UuidIdentity,
    service_epoch: &UuidIdentity,
    mcp_servers: &[acp_client_runtime::McpHttpServer],
    scratch_root: Option<std::path::PathBuf>,
    mcp_tokens: Arc<collaboration_service::SessionMcpTokenRegistry>,
    clock: Arc<dyn router_clock::RuntimeClock>,
) -> io::Result<ProviderStartupComposition> {
    let hub = store.as_ref().map(|store| {
        Arc::new(
            ProviderSessionEventHub::new(
                clock.clone(),
                Arc::new(collaboration_service::StoreRegistrationScopeLookup::new(
                    Arc::new(switchboard_session_store::SharedSessionStore::new(
                        store.clone(),
                    )),
                )),
            )
            .with_session_log(Arc::clone(&session_log)),
        )
    });
    let mut bindings = Vec::new();
    let mut endpoints = Vec::with_capacity(configured.len());
    let mut retirements = Vec::new();
    let mut cache_warm_endpoints = Vec::new();
    let mut work_roots = Vec::new();
    for mut provider in configured {
        if harness_accounts.is_some() {
            provider.resolve_managed_cursor()?;
        }
        match provider {
            ExternalProviderStartup::Unavailable {
                provider,
                reason,
                fix,
            } => {
                endpoints.push(unavailable_endpoint(
                    service_id,
                    provider,
                    reason,
                    fix,
                    clock.as_ref(),
                )?);
            }
            ExternalProviderStartup::Launch(binding) if store.is_none() => {
                endpoints.push(unavailable_endpoint(
                    service_id,
                    binding.provider,
                    text("provider operation storage unavailable")?,
                    text("repair the router root storage and restart the Host")?,
                    clock.as_ref(),
                )?);
            }
            ExternalProviderStartup::Launch(binding) => {
                let executable = binding.launch.executable.display().to_string();
                let mut launch = binding.launch.clone();
                if binding.provider == ProviderKind::ClaudeCode
                    && !crate::global_claude_executable::bind_global_claude_executable(
                        &mut launch.environment,
                    )
                {
                    endpoints.push(unavailable_endpoint(
                        service_id,
                        binding.provider,
                        text("global Claude executable is unavailable on the Host launch PATH")?,
                        text("install Claude Code globally, ensure claude is on the Host PATH, then restart the Host")?,
                        clock.as_ref(),
                    )?);
                    continue;
                }
                // Every further managed Claude worker starts from this same launch,
                // before any account configuration is applied to it.
                let claude_template_launch = launch.clone();
                // With accounts on, Claude starts only under one of the owner's
                // managed profiles, never on the Host's ambient environment.
                let claude_account = if binding.provider == ProviderKind::ClaudeCode
                    && let Some(accounts) = &harness_accounts
                {
                    match crate::claude_account_startup::start_claude_under_account(
                        accounts,
                        account_owner.as_ref(),
                        &mut launch,
                    )
                    .await
                    {
                        Ok(spec) => Some((accounts, spec)),
                        Err(reason) => {
                            endpoints.push(unavailable_endpoint(
                                service_id,
                                binding.provider,
                                text(&format!("No usable managed Claude account: {reason}"))?,
                                text("Sign in to an isolated Claude profile owned by this Mac's enrolled owner, then restart the Host")?,
                                clock.as_ref(),
                            )?);
                            continue;
                        }
                    }
                } else {
                    None
                };
                let profile = built_in_provider_profile(binding.provider);
                launch.persistence_target = profile.persistence_target;
                let endpoint = EndpointRef {
                    service_id: service_id.clone(),
                    endpoint_id: binding.endpoint_id.clone(),
                };
                let behavior: Arc<dyn acp_client_runtime::ProviderBehavior> = match binding.provider
                {
                    ProviderKind::Cursor => Arc::new(acp_provider_adapters::CursorAcpBehavior),
                    ProviderKind::Antigravity => {
                        Arc::new(acp_provider_adapters::AntigravityAcpBehavior)
                    }
                    ProviderKind::ClaudeCode => {
                        let prepared =
                            acp_provider_adapters::prepare_claude_launch(launch, |budget| {
                                clock.sleep_for(budget)
                            })
                            .await;
                        match &prepared.qualification {
                            Ok(identity) => tracing::info!(
                                node = %identity.node.display(), node_version = %identity.node_version,
                                library = %identity.library.display(), sdk = %identity.sdk.display(),
                                "qualified Claude ACP metadata launch"
                            ),
                            Err(reason) => tracing::debug!(
                                ?reason,
                                "Claude skill metadata launch is unqualified"
                            ),
                        }
                        launch = prepared.launch;
                        Arc::new(acp_provider_adapters::ClaudeAcpBehavior::new(
                            prepared.skill_source,
                        ))
                    }
                };
                let hub_endpoint = message_board::SessionEndpointRef {
                    service_id: message_board::ServiceId::try_from(String::from(
                        service_id.clone(),
                    ))
                    .map_err(io::Error::other)?,
                    endpoint_id: message_board::EndpointId::try_from(String::from(
                        binding.endpoint_id.clone(),
                    ))
                    .map_err(io::Error::other)?,
                };
                let auto_realization =
                    crate::provider_operation_settlement::provider_auto_realization(
                        behavior.auto_permission_mode().realization,
                    );
                let servers: Vec<acp_client_runtime::McpHttpServer> = mcp_servers
                    .iter()
                    .cloned()
                    .map(|server| match &binding.mcp_stdio_bridge {
                        Some(bridge) => server.with_stdio_bridge(bridge.clone()),
                        None => server,
                    })
                    .collect();
                let event_hub = Arc::clone(
                    hub.as_ref()
                        .ok_or_else(|| io::Error::other("provider session hub unavailable"))?,
                );
                let claude_template = claude_account.as_ref().map(|_| {
                    let mut launch = claude_template_launch.clone();
                    launch.persistence_target = profile.persistence_target;
                    crate::claude_managed_workers::ClaudeWorkerTemplate {
                        launch,
                        servers: servers.clone(),
                        hub: event_hub.clone(),
                        hub_endpoint: hub_endpoint.clone(),
                        clock: clock.clone(),
                        endpoint_id: String::from(binding.endpoint_id.clone()),
                    }
                });
                let cursor_start = if let (ProviderKind::Cursor, Some(runtime)) =
                    (binding.provider, harness_accounts.as_ref())
                {
                    let spec = match &account_owner {
                        Some(person) => runtime
                            .prepare_cursor_startup_launch(person, &launch.executable)
                            .await
                            .ok(),
                        None => None,
                    };
                    let Some(spec) = spec else {
                        endpoints.push(unavailable_endpoint(
                            service_id,
                            binding.provider,
                            text("No eligible managed Cursor account")?,
                            text("Sign in to an isolated Cursor profile for this machine owner")?,
                            clock.as_ref(),
                        )?);
                        continue;
                    };
                    crate::apply_cursor_launch_spec(&mut launch, &spec);
                    Some((runtime, spec))
                } else {
                    None
                };
                let pending_door = if binding.provider == ProviderKind::Antigravity
                    && let Some(accounts) = &harness_accounts
                {
                    match PendingAntigravityDoor::prepare(
                        accounts.clone(),
                        account_owner.as_ref(),
                        &mut launch,
                    )
                    .await
                    {
                        Ok(door) => Some(door),
                        Err(reason) => {
                            endpoints.push(unavailable_endpoint(
                                service_id,
                                binding.provider,
                                text(reason)?,
                                text("Check the configured Antigravity executable and sign in to a managed profile, then restart the Host")?,
                                clock.as_ref(),
                            )?);
                            continue;
                        }
                    }
                } else {
                    None
                };
                let mut accounts = Vec::new();
                let mut first = None;
                let runtime = if binding.provider == ProviderKind::Antigravity
                    && harness_accounts.is_none()
                {
                    let operations = store
                        .as_ref()
                        .ok_or_else(|| io::Error::other("provider store unavailable"))?;
                    match antigravity_startup::start_profiles(
                        &binding,
                        operations,
                        &endpoint,
                        servers,
                        event_hub,
                        hub_endpoint,
                        clock.clone(),
                    )
                    .await
                    {
                        Ok(started) => accounts = started,
                        Err(error) => {
                            tracing::warn!(%error,"Antigravity account startup unavailable")
                        }
                    }
                    let Some((runtime, profile)) = accounts.pop() else {
                        endpoints.push(unavailable_endpoint(service_id,binding.provider,text("No signed-in Antigravity account is available")?,text("Run codex-router account antigravity add --label <name> or sign in again, then restart the Host")?,clock.as_ref())?);
                        continue;
                    };
                    first = Some(profile);
                    Ok(runtime)
                } else {
                    ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
                        launch,
                        profile.model_picker,
                        servers,
                        event_hub,
                        hub_endpoint,
                        behavior,
                        clock.clone(),
                    )
                    .await
                };
                let antigravity_door = if let Some(door) = pending_door {
                    match &runtime {
                        Ok(worker) if !worker.retirement().is_cancelled() => match door.confirm() {
                            Ok(ready) => Some(ready),
                            Err(error) => {
                                tracing::warn!(%error,"Antigravity account startup confirmation failed");
                                endpoints.push(unavailable_endpoint(
                                    service_id,
                                    binding.provider,
                                    text("Antigravity worker confirmation failed")?,
                                    text("Restart the Host")?,
                                    clock.as_ref(),
                                )?);
                                continue;
                            }
                        },
                        Ok(_) | Err(_) => {
                            drop(door);
                            endpoints.push(unavailable_endpoint(
                                service_id,
                                binding.provider,
                                text("Managed Antigravity worker failed to initialize")?,
                                text(profile.install_fix)?,
                                clock.as_ref(),
                            )?);
                            continue;
                        }
                    }
                } else {
                    None
                };
                let mut claude_managed = None;
                // The account door becomes ready only once its worker initialized.
                if let Some((accounts, spec)) = &claude_account {
                    let ready = match &runtime {
                        Ok(_) => accounts
                            .confirm_claude_startup_door_ready(spec)
                            .map_err(|error| error.to_string()),
                        Err(error) => Err(error.to_string()),
                    };
                    if let Err(reason) = ready {
                        if let Err(error) =
                            accounts.fail_claude_door_start(spec.profile_id, spec.epoch)
                        {
                            tracing::warn!(%error, "the Claude account door could not record its failed start");
                        }
                        if runtime.is_ok() {
                            endpoints.push(unavailable_endpoint(
                                service_id,
                                binding.provider,
                                text(&format!(
                                    "Claude account door did not become ready: {reason}"
                                ))?,
                                text("Restart the Host")?,
                                clock.as_ref(),
                            )?);
                            continue;
                        }
                    } else if let (Some(owner), Some(template)) =
                        (account_owner.clone(), claude_template)
                    {
                        claude_managed =
                            Some(crate::claude_managed_workers::managed_claude_endpoint(
                                accounts, owner, spec, template,
                            ));
                    }
                }
                let cursor_door = if let Some((accounts, spec)) = cursor_start {
                    if runtime.is_ok() && accounts.confirm_cursor_startup_door_ready(&spec).is_ok()
                    {
                        Some(CursorStartupDoor {
                            accounts: Arc::downgrade(accounts),
                            profile: spec.profile_id(),
                            epoch: spec.door_epoch,
                        })
                    } else {
                        if let Err(error) =
                            accounts.fail_cursor_door_start(spec.profile_id(), spec.door_epoch)
                        {
                            tracing::warn!(%error, "could not mark failed Cursor startup unhealthy");
                        }
                        if runtime.is_ok() {
                            endpoints.push(unavailable_endpoint(
                                service_id,
                                binding.provider,
                                text("Cursor account initialization expired")?,
                                text("Restart the Host")?,
                                clock.as_ref(),
                            )?);
                            continue;
                        }
                        None
                    }
                } else {
                    None
                };
                match runtime {
                    Ok(runtime) => {
                        runtime
                            .set_endpoint_id(String::from(binding.endpoint_id.clone()))
                            .await;
                        let generation_number = generation_number(binding.provider)?;
                        let runtime_name = runtime
                            .admission()
                            .runtime_name
                            .clone()
                            .unwrap_or_else(|| profile.fallback_runtime_name.to_owned());
                        let runtime_identity = ProviderRuntimeIdentity {
                            provider: binding.provider,
                            runtime_name: text(&runtime_name)?,
                            runtime_version: runtime
                                .admission()
                                .runtime_version
                                .clone()
                                .map(NonEmptyText::try_from)
                                .transpose()
                                .map_err(io::Error::other)?,
                        };
                        let capabilities = provider_capabilities(
                            runtime.admission().supports_load,
                            collaboration_mcp_route(
                                runtime.admission().supports_mcp_http,
                                binding.mcp_stdio_bridge.is_some(),
                            ),
                        )?;
                        let binding_id =
                            ProviderBindingId::try_from(String::from(new_service_uuid()?))
                                .map_err(io::Error::other)?;
                        let generation = CodexGeneration {
                            service_epoch: service_epoch.clone(),
                            generation: generation_number,
                        };
                        let identity = ProviderBindingIdentity {
                            endpoint: endpoint.clone(),
                            binding_id: binding_id.clone(),
                            runtime: runtime_identity.clone(),
                            transport: ProviderTransport::StdioAcp,
                            generation,
                            capabilities: capabilities.clone(),
                        };
                        let description = EndpointDescription {
                            endpoint,
                            label: binding.label,
                            availability: EndpointAvailability::Available {
                                observed_at: observed_at(clock.as_ref())?,
                            },
                            channels: vec![ChannelDescription::ExternalProvider {
                                transport: ProviderTransport::StdioAcp,
                                binding_id,
                                binding_generation: generation_number,
                                runtime: runtime_identity,
                                capabilities,
                                auto_realization: Some(auto_realization),
                            }],
                        };
                        // Every provider has a keep-warm harness; whether it warms
                        // is Central's policy, or its local setting without Central.
                        cache_warm_endpoints.push((
                            binding.provider,
                            description.endpoint.clone(),
                            binding.cache_warm,
                        ));
                        work_roots.push((
                            description.endpoint.clone(),
                            crate::provider_session_setup::session_work_roots::ProviderWorkRoots {
                                roots: binding.work_roots.clone(),
                            },
                        ));
                        let retirement = first.as_ref().map_or_else(
                            || runtime.retirement(),
                            ProfileLaunch::endpoint_retirement,
                        );
                        let (claude_usage, claude_boot) = claude_managed.take().unzip();
                        // A managed Claude endpoint outlives each of its workers.
                        let retirement = claude_boot.as_ref().map_or(
                            retirement,
                            |boot: &crate::external_provider_supervisor::ClaudeManagedBoot| {
                                boot.retired.clone()
                            },
                        );
                        retirements.push((
                            ProviderRetirement {
                                signal: retirement,
                                cursor_door,
                                antigravity_door,
                                claude_usage: claude_usage.flatten(),
                            },
                            description.clone(),
                        ));
                        endpoints.push(description);
                        let mut primary = runtime.into_binding(identity.clone());
                        primary.profile = first;
                        primary.claude = claude_boot;
                        bindings.push(primary);
                        for (runtime, profile) in accounts {
                            let mut entry = runtime.into_binding(identity.clone());
                            entry.profile = Some(profile);
                            bindings.push(entry);
                        }
                    }
                    Err(error) => {
                        endpoints.push(unavailable_endpoint(
                            service_id,
                            binding.provider,
                            text(&provider_startup_failure_reason(&executable, &error))?,
                            text(profile.install_fix)?,
                            clock.as_ref(),
                        )?);
                    }
                }
            }
        }
    }
    let supervisor = match store {
        Some(store) if !endpoints.is_empty() => Some(Arc::new(
            ExternalProviderSupervisor::new_with_mcp_tokens(
                bindings,
                store,
                hub.clone(),
                scratch_root.map(|root| {
                    crate::provider_session_scratch::provider_scratch_preparer(root, clock.clone())
                }),
                clock,
                mcp_tokens,
            )
            .map_err(io::Error::other)?,
        )),
        _ => None,
    };
    if let Some(supervisor) = &supervisor {
        for (endpoint, roots) in work_roots {
            supervisor.set_work_roots(&endpoint, roots);
        }
    }
    Ok(ProviderStartupComposition {
        supervisor,
        hub,
        endpoints,
        retirements,
        cache_warm_endpoints,
    })
}

fn provider_startup_failure_reason(
    executable: &str,
    error: &crate::ExternalProviderRuntimeError,
) -> String {
    format!("provider launch or initialize failed for {executable}: {error}")
}

fn unavailable_endpoint(
    service_id: &UuidIdentity,
    provider: ProviderKind,
    reason: NonEmptyText,
    fix: NonEmptyText,
    clock: &dyn router_clock::RuntimeClock,
) -> io::Result<EndpointDescription> {
    let profile = built_in_provider_profile(provider);
    let (endpoint_id, label) = (provider.canonical_endpoint_id(), profile.label);
    Ok(EndpointDescription {
        endpoint: EndpointRef {
            service_id: service_id.clone(),
            endpoint_id: EndpointId::try_from(endpoint_id.to_owned()).map_err(io::Error::other)?,
        },
        label: text(label)?,
        availability: EndpointAvailability::Unavailable {
            observed_at: observed_at(clock)?,
            reason,
            fix: Some(fix),
        },
        channels: Vec::new(),
    })
}

fn observed_at(clock: &dyn router_clock::RuntimeClock) -> io::Result<ObservationTimestamp> {
    ObservationTimestamp::try_from(
        clock
            .utc_now()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    )
    .map_err(io::Error::other)
}

pub(crate) async fn publish_provider_retirement(
    retirement: ProviderRetirement,
    mut description: EndpointDescription,
    directory: collaboration_runtime::EndpointDirectory,
    clock: Arc<dyn router_clock::RuntimeClock>,
) -> io::Result<()> {
    let ProviderRetirement {
        signal,
        cursor_door,
        antigravity_door,
        claude_usage,
    } = retirement;
    signal.cancelled().await;
    // The usage feed drains before the endpoint says it is gone.
    if let Some(usage) = claude_usage {
        usage.stop().await;
    }
    drop(antigravity_door);
    if let Some(door) = cursor_door
        && let Some(accounts) = door.accounts.upgrade()
        && let Err(error) = accounts.on_cursor_door_crashed(door.profile, door.epoch)
    {
        tracing::warn!(%error, "could not mark retired Cursor startup door unhealthy");
    }
    description.availability = EndpointAvailability::Unavailable {
        observed_at: observed_at(clock.as_ref())?,
        reason: text("provider process retired")?,
        fix: Some(text("restart the Host to relaunch the provider")?),
    };
    directory.publish(description)
}

fn text(value: &str) -> io::Result<NonEmptyText> {
    NonEmptyText::try_from(value.to_owned()).map_err(io::Error::other)
}

fn generation_number(provider: ProviderKind) -> io::Result<GenerationNumber> {
    GenerationNumber::try_from(built_in_provider_profile(provider).generation_ordinal)
        .map_err(io::Error::other)
}

#[cfg(test)]
#[path = "provider_startup_model_picker_test.rs"]
mod model_picker_tests;

/// How an agent's sessions reach the Router's MCP endpoints, if at all.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CollaborationMcpRoute {
    /// The agent advertised HTTP MCP.
    AdvertisedHttp,
    /// Every ACP agent runs client-supplied stdio MCP servers; the Router
    /// supplies its bridge.
    RouterStdioBridge,
    Unavailable,
}

const fn collaboration_mcp_route(
    supports_mcp_http: bool,
    has_stdio_bridge: bool,
) -> CollaborationMcpRoute {
    match (supports_mcp_http, has_stdio_bridge) {
        (true, _) => CollaborationMcpRoute::AdvertisedHttp,
        (false, true) => CollaborationMcpRoute::RouterStdioBridge,
        (false, false) => CollaborationMcpRoute::Unavailable,
    }
}

fn provider_capabilities(
    supports_load: bool,
    collaboration_mcp: CollaborationMcpRoute,
) -> io::Result<ProviderCapabilities> {
    ProviderCapabilities::try_from(vec![
        ProviderCapability {
            name: ProviderCapabilityName::Create,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        },
        ProviderCapability {
            name: ProviderCapabilityName::Prompt,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        },
        ProviderCapability {
            name: ProviderCapabilityName::Load,
            status: if supports_load {
                ProviderCapabilityStatus::Supported
            } else {
                ProviderCapabilityStatus::Unsupported
            },
            evidence: if supports_load {
                ProviderCapabilityEvidence::Advertised
            } else {
                ProviderCapabilityEvidence::NotAvailable
            },
        },
        ProviderCapability {
            name: ProviderCapabilityName::Cancel,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        },
        ProviderCapability {
            name: ProviderCapabilityName::Permissions,
            status: ProviderCapabilityStatus::Unverified,
            evidence: ProviderCapabilityEvidence::NotAvailable,
        },
        ProviderCapability {
            name: ProviderCapabilityName::CollaborationMcp,
            status: match collaboration_mcp {
                CollaborationMcpRoute::AdvertisedHttp
                | CollaborationMcpRoute::RouterStdioBridge => ProviderCapabilityStatus::Supported,
                CollaborationMcpRoute::Unavailable => ProviderCapabilityStatus::Unsupported,
            },
            evidence: match collaboration_mcp {
                CollaborationMcpRoute::AdvertisedHttp => ProviderCapabilityEvidence::Advertised,
                CollaborationMcpRoute::RouterStdioBridge => {
                    ProviderCapabilityEvidence::RouterQualified
                }
                CollaborationMcpRoute::Unavailable => ProviderCapabilityEvidence::NotAvailable,
            },
        },
        ProviderCapability {
            name: ProviderCapabilityName::CallerDetach,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::RouterQualified,
        },
    ])
    .map_err(io::Error::other)
}

#[cfg(test)]
#[path = "provider_startup_composition_test.rs"]
mod tests;
