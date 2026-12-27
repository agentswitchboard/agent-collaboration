//! Isolated provider admission and endpoint publication for one Host start.
mod antigravity_executable;
#[path = "antigravity_startup.rs"]
mod antigravity_startup;
mod endpoint_description;
mod launch_inputs;
mod managed_endpoint_startup;
use crate::built_in_provider_profile::built_in_provider_profile;
use crate::external_provider_supervisor::ProfileLaunch;
use crate::provider_endpoint_capabilities::published_capabilities;
use crate::{ExternalProviderLaunchBinding, ExternalProviderRuntime, ExternalProviderSupervisor};
#[cfg(test)]
pub(crate) use antigravity_startup::start_profiles as start_fixture_profiles;
use collaboration_protocol::{
    ChannelDescription, CodexGeneration, EndpointAvailability, EndpointDescription, EndpointRef,
    NonEmptyText, ProviderBindingId, ProviderBindingIdentity, ProviderKind,
    ProviderRuntimeIdentity, ProviderTransport, UuidIdentity,
};
use collaboration_runtime::new_service_uuid;
use endpoint_description::{
    generation_number, observed_at, provider_startup_failure_reason, text, unavailable_endpoint,
};
pub use launch_inputs::ExternalProviderStartup;
pub(crate) use launch_inputs::resolve_account_cli_paths;
#[cfg(test)]
use launch_inputs::resolve_account_executable;
use managed_endpoint_startup::{ManagedEndpointInputs, open_managed_endpoint};
use std::{io, sync::Arc};
use switchboard_session_events::ProviderSessionEventHub;
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
#[cfg(test)]
use {collaboration_protocol::ObservationTimestamp, std::path::Path};

/// What retires with a provider: the signal that it has gone, and the managed
/// Claude endpoint's usage feed.
pub(crate) struct ProviderRetirement {
    signal: CancellationToken,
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
    let mut managed = Vec::new();
    for provider in configured {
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
                let profile = built_in_provider_profile(binding.provider);
                launch.persistence_target = profile.persistence_target;
                let endpoint = EndpointRef {
                    service_id: service_id.clone(),
                    endpoint_id: binding.endpoint_id.clone(),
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
                if let Some(accounts) = &harness_accounts
                    && binding.provider != ProviderKind::Cursor
                {
                    let inputs = ManagedEndpointInputs {
                        binding: &binding,
                        accounts,
                        owner: account_owner.as_ref(),
                        servers,
                        hub: event_hub,
                        hub_endpoint,
                        clock: clock.clone(),
                    };
                    let opened = match open_managed_endpoint(inputs).await {
                        Ok(opened) => opened,
                        Err(refusal) => {
                            endpoints.push(unavailable_endpoint(
                                service_id,
                                binding.provider,
                                text(&refusal.reason)?,
                                text(refusal.fix)?,
                                clock.as_ref(),
                            )?);
                            continue;
                        }
                    };
                    let (identity, description) = describe_endpoint(
                        &binding,
                        endpoint,
                        service_epoch,
                        &opened.admission,
                        opened.auto_realization,
                        clock.as_ref(),
                    )?;
                    publish_settings(
                        &binding,
                        &description,
                        &mut cache_warm_endpoints,
                        &mut work_roots,
                    );
                    retirements.push((
                        ProviderRetirement {
                            // The endpoint outlives each of its workers.
                            signal: opened.boot.retired.clone(),
                            claude_usage: opened.usage,
                        },
                        description.clone(),
                    ));
                    endpoints.push(description);
                    managed.push((identity, opened.boot));
                    continue;
                }
                let behavior: Arc<dyn acp_client_runtime::ProviderBehavior> = match binding.provider
                {
                    ProviderKind::Cursor => Arc::new(acp_provider_adapters::CursorAcpBehavior),
                    ProviderKind::Antigravity => {
                        Arc::new(crate::antigravity_managed_workers::on_personal_settings(
                            binding.personal_settings.as_ref(),
                        ))
                    }
                    ProviderKind::ClaudeCode => {
                        let (prepared, behavior) = crate::claude_managed_workers::qualified(
                            launch,
                            clock.as_ref(),
                            binding.personal_settings.as_ref(),
                        )
                        .await;
                        launch = prepared;
                        behavior
                    }
                };
                let auto_realization =
                    crate::provider_operation_settlement::provider_auto_realization(
                        behavior.auto_permission_mode().realization,
                    );
                let mut accounts = Vec::new();
                let mut first = None;
                let runtime = if binding.provider == ProviderKind::Antigravity {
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
                match runtime {
                    Ok(runtime) => {
                        runtime
                            .set_endpoint_id(String::from(binding.endpoint_id.clone()))
                            .await;
                        let (identity, description) = describe_endpoint(
                            &binding,
                            endpoint,
                            service_epoch,
                            runtime.admission(),
                            auto_realization,
                            clock.as_ref(),
                        )?;
                        publish_settings(
                            &binding,
                            &description,
                            &mut cache_warm_endpoints,
                            &mut work_roots,
                        );
                        let retirement = first.as_ref().map_or_else(
                            || runtime.retirement(),
                            ProfileLaunch::endpoint_retirement,
                        );
                        let mut primary = runtime.into_binding(identity.clone());
                        retirements.push((
                            ProviderRetirement {
                                signal: retirement,
                                claude_usage: None,
                            },
                            description.clone(),
                        ));
                        endpoints.push(description);
                        primary.profile = first;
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
            ExternalProviderSupervisor::new_with_managed_endpoints(
                bindings,
                managed,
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

type WorkRoots = Vec<(
    EndpointRef,
    crate::provider_session_setup::session_work_roots::ProviderWorkRoots,
)>;

/// The endpoint's identity in this Host run, and what clients see of it.
fn describe_endpoint(
    binding: &ExternalProviderLaunchBinding,
    endpoint: EndpointRef,
    service_epoch: &UuidIdentity,
    admission: &acp_client_runtime::ExternalProviderAdmission,
    auto_realization: collaboration_protocol::ProviderAutoRealization,
    clock: &dyn router_clock::RuntimeClock,
) -> io::Result<(ProviderBindingIdentity, EndpointDescription)> {
    let profile = built_in_provider_profile(binding.provider);
    let generation_number = generation_number(binding.provider)?;
    let runtime_name = admission.runtime_name.as_deref();
    let runtime = ProviderRuntimeIdentity {
        provider: binding.provider,
        runtime_name: text(runtime_name.unwrap_or(profile.fallback_runtime_name))?,
        runtime_version: admission
            .runtime_version
            .clone()
            .map(NonEmptyText::try_from)
            .transpose()
            .map_err(io::Error::other)?,
    };
    let capabilities = published_capabilities(admission, binding.mcp_stdio_bridge.is_some())?;
    let binding_id =
        ProviderBindingId::try_from(String::from(new_service_uuid()?)).map_err(io::Error::other)?;
    let identity = ProviderBindingIdentity {
        endpoint: endpoint.clone(),
        binding_id: binding_id.clone(),
        runtime: runtime.clone(),
        transport: ProviderTransport::StdioAcp,
        generation: CodexGeneration {
            service_epoch: service_epoch.clone(),
            generation: generation_number,
        },
        capabilities: capabilities.clone(),
    };
    let description = EndpointDescription {
        endpoint,
        label: binding.label.clone(),
        availability: EndpointAvailability::Available {
            observed_at: observed_at(clock)?,
        },
        channels: vec![ChannelDescription::ExternalProvider {
            transport: ProviderTransport::StdioAcp,
            binding_id,
            binding_generation: generation_number,
            runtime,
            capabilities,
            auto_realization: Some(auto_realization),
        }],
    };
    Ok((identity, description))
}

fn publish_settings(
    binding: &ExternalProviderLaunchBinding,
    description: &EndpointDescription,
    cache_warm_endpoints: &mut Vec<(ProviderKind, EndpointRef, Option<crate::CacheWarmSetting>)>,
    work_roots: &mut WorkRoots,
) {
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
}

pub(crate) async fn publish_provider_retirement(
    retirement: ProviderRetirement,
    mut description: EndpointDescription,
    directory: collaboration_runtime::EndpointDirectory,
    clock: Arc<dyn router_clock::RuntimeClock>,
) -> io::Result<()> {
    let ProviderRetirement {
        signal,
        claude_usage,
    } = retirement;
    signal.cancelled().await;
    // The usage feed drains before the endpoint says it is gone.
    if let Some(usage) = claude_usage {
        usage.stop().await;
    }
    description.availability = EndpointAvailability::Unavailable {
        observed_at: observed_at(clock.as_ref())?,
        reason: text("provider process retired")?,
        fix: Some(text("restart the Host to relaunch the provider")?),
    };
    directory.publish(description)
}

#[cfg(test)]
#[path = "provider_startup_model_picker_test.rs"]
mod model_picker_tests;

#[cfg(test)]
#[path = "provider_startup_composition_test.rs"]
mod tests;
