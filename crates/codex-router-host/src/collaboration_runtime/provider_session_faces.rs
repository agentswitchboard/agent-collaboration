//! The per-provider session faces a Host start binds: each supervised provider endpoint backs
//! the ACP channel's provider sessions and, once the owner is known, gets its own private
//! router-session app-server socket.
use super::create_private_socket_directory;
use crate::{ExternalProviderSupervisor, ProviderAcpDeliveryRoute};
use collaboration_protocol::EndpointDescription;
use collaboration_runtime::{AcpChannelListener, RouterSessionAppServerListener};
use std::{io, path::Path, sync::Arc};
use switchboard_session_events::ProviderSessionEventHub;
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;

/// What a Host start has composed for its providers; the faces exist only when all four
/// provider owners do.
pub(super) struct ProviderSessionFaceInputs<'inputs> {
    pub supervisor: Option<&'inputs Arc<ExternalProviderSupervisor>>,
    pub delivery: Option<&'inputs Arc<ProviderAcpDeliveryRoute>>,
    pub hub: Option<&'inputs Arc<ProviderSessionEventHub>>,
    pub store: Option<&'inputs Arc<Mutex<ProviderOperationStore>>>,
    pub owner_human_id: Option<&'inputs message_board::HumanId>,
    pub clock: &'inputs Arc<dyn router_clock::RuntimeClock>,
    pub service_directory: &'inputs Path,
    pub codex_home: &'inputs Path,
    pub own_program_policy: &'inputs switchboard_local_peer_auth::OwnProgramPolicy,
}

/// Attaches each supervised provider endpoint to `acp` and binds its router-session
/// app-server socket under `router-sessions/` when the owner is known.
pub(super) fn bind_provider_session_faces(
    mut acp: AcpChannelListener,
    face_endpoints: Vec<EndpointDescription>,
    inputs: &ProviderSessionFaceInputs<'_>,
) -> io::Result<(AcpChannelListener, Vec<RouterSessionAppServerListener>)> {
    let mut app_servers = Vec::new();
    let (Some(supervisor), Some(delivery), Some(hub), Some(store)) =
        (inputs.supervisor, inputs.delivery, inputs.hub, inputs.store)
    else {
        return Ok((acp, app_servers));
    };
    let events: Arc<dyn collaboration_contracts::SessionEventHub> =
        Arc::new(collaboration_service::JoinedSessionEventHub::new(
            hub.clone(),
            Arc::new(switchboard_session_store::SharedSessionStore::new(
                store.clone(),
            )),
        ));
    let commands: Arc<dyn collaboration_contracts::SessionCommandPort> =
        Arc::new(crate::HostSessionCommandPort::new(
            Arc::clone(supervisor),
            Arc::clone(delivery),
            Arc::clone(&events),
            Arc::clone(store),
            Arc::clone(inputs.clock),
        ));

    let socket_directory = inputs.service_directory.join("router-sessions");
    if inputs.owner_human_id.is_some() {
        create_private_socket_directory(&socket_directory)?;
    }
    for description in face_endpoints {
        if !supervisor.has_binding(&description.endpoint) {
            continue;
        }
        let endpoint = message_board::SessionEndpointRef {
            service_id: message_board::ServiceId::try_from(String::from(
                description.endpoint.service_id.clone(),
            ))
            .map_err(io::Error::other)?,
            endpoint_id: message_board::EndpointId::try_from(String::from(
                description.endpoint.endpoint_id.clone(),
            ))
            .map_err(io::Error::other)?,
        };
        acp = acp.with_provider_session_backend(
            endpoint.clone(),
            Arc::clone(&commands),
            Arc::clone(&events),
            Arc::clone(inputs.clock),
        );
        let Some(owner_human_id) = inputs.owner_human_id else {
            continue;
        };
        let context = collaboration_runtime::RouterSessionAppServerContext::new(
            endpoint,
            message_board::Identity::Human {
                human_id: owner_human_id.clone(),
            },
            Arc::clone(&commands),
            Arc::clone(&events),
            Arc::new(
                crate::provider_model_catalog_adapter::SupervisorModelCatalog::new(Arc::clone(
                    supervisor,
                )),
            ),
        )
        .with_project_trust(Arc::new(
            codex_native_integration::CodexHomeProjectTrust::new(inputs.codex_home.to_path_buf()),
        ));
        let socket_path = socket_directory.join(format!(
            "{}.sock",
            String::from(description.endpoint.endpoint_id.clone())
        ));
        app_servers.push(
            RouterSessionAppServerListener::bind(&socket_path, Arc::new(context))?
                .with_own_program_policy(inputs.own_program_policy.clone()),
        );
    }
    Ok((acp, app_servers))
}
