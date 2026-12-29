//! Compose client-specific message routes behind one Host-owned router.
use crate::host_push_delivery::HostTextRoutes;
use crate::{ClaudeCodePeerDeliveryRoute, ExternalProviderSupervisor, ProviderAcpDeliveryRoute};
use claude_code_peer_messaging::{ClaudeCodePeerSocket, ClaudeCodeSessionRegistry};
use collaboration_contracts::SessionDeliveryRoute;
use collaboration_protocol::{EndpointId, EndpointRef};
use collaboration_runtime::CodexBackendDirectory;
use collaboration_runtime::EndpointDirectory;
use collaboration_runtime::SessionDeliveryRouter;
use std::{collections::HashSet, io, path::PathBuf, sync::Arc};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;

pub(crate) struct SessionMessageRouteComposition {
    pub(crate) router: Arc<SessionDeliveryRouter>,
    pub(crate) provider_route: Option<Arc<ProviderAcpDeliveryRoute>>,
    /// The same Codex and Claude Code routes, for pushing inbox notices and wakes.
    pub(crate) host_text_routes: HostTextRoutes,
}

pub(crate) struct SessionMessageRouteInputs {
    pub(crate) clock: Arc<dyn router_clock::RuntimeClock>,
    pub(crate) provider_endpoints: HashSet<EndpointRef>,
    pub(crate) directory: EndpointDirectory,
    pub(crate) codex_servers: Arc<dyn CodexBackendDirectory>,
    pub(crate) unmaterialized_threads: Arc<collaboration_runtime::UnmaterializedThreadHolder>,
    pub(crate) provider_supervisor: Option<Arc<ExternalProviderSupervisor>>,
    pub(crate) provider_store: Option<Arc<Mutex<ProviderOperationStore>>>,
    pub(crate) peer_registry_directory: PathBuf,
}

pub(crate) fn compose_session_message_routes(
    inputs: SessionMessageRouteInputs,
) -> io::Result<SessionMessageRouteComposition> {
    let SessionMessageRouteInputs {
        clock,
        provider_endpoints,
        directory,
        codex_servers,
        unmaterialized_threads,
        provider_supervisor,
        provider_store,
        peer_registry_directory,
    } = inputs;
    let service_id = codex_servers.shared().endpoint.service_id.clone();
    let codex_endpoint = codex_servers.shared().endpoint.clone();
    let codex_route = Arc::new(collaboration_runtime::CodexAppServerDeliveryRoute::new(
        service_id.clone(),
        directory.clone(),
        codex_servers,
        unmaterialized_threads,
    ));
    let claude_peer_socket = Arc::new(ClaudeCodePeerSocket::new(peer_registry_directory.clone()));
    let peer_route = Arc::new(ClaudeCodePeerDeliveryRoute::new(
        EndpointRef {
            service_id: service_id.clone(),
            endpoint_id: EndpointId::try_from("claude-local".to_owned())
                .map_err(io::Error::other)?,
        },
        Arc::new(ClaudeCodeSessionRegistry::new(peer_registry_directory)),
        Arc::clone(&claude_peer_socket),
    ));
    let host_text_routes = HostTextRoutes {
        codex_route: Arc::clone(&codex_route),
        codex_endpoint,
        claude_peer_socket,
    };
    let mut routes: Vec<Arc<dyn SessionDeliveryRoute>> = vec![codex_route];
    let provider_route = match (provider_supervisor, provider_store) {
        (Some(supervisor), Some(store)) => {
            crate::prompt_session_loader::SavedSessionPromptLoader::install(
                &supervisor,
                Arc::clone(&store),
                peer_route.clone(),
            );
            let route = Arc::new(ProviderAcpDeliveryRoute::new(
                service_id,
                provider_endpoints,
                directory,
                supervisor,
                store,
                peer_route.clone(),
                clock,
            ));
            routes.push(route.clone());
            Some(route)
        }
        (None, _) => None,
        (Some(_), None) => {
            return Err(io::Error::other(
                "provider delivery requires the provider operation store",
            ));
        }
    };
    routes.push(peer_route);
    Ok(SessionMessageRouteComposition {
        router: Arc::new(SessionDeliveryRouter::new(routes)),
        provider_route,
        host_text_routes,
    })
}

pub(crate) fn default_peer_registry_directory() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("HOME is required for Claude Code peer discovery"))?;
    Ok(home.join(".claude/sessions"))
}
