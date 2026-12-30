//! Shared conversation controls for pending settlement tests.
use crate::collaboration_runtime::application_composition::saved_session_control;
use collaboration_contracts::{MachineIdentity, RouterIdentity};
use collaboration_runtime::{EndpointDirectory, NativeControlBackend, UnmaterializedThreadHolder};
use collaboration_service::collaboration_application::ConversationOperations;
use serde_json::json;
use std::sync::Arc;
pub(super) fn conversations(
    supervisor: &Arc<crate::ExternalProviderSupervisor>,
    parent: &collaboration_protocol::SessionRef,
) -> ConversationOperations {
    let id = parent.endpoint.service_id.clone();
    let identity = RouterIdentity::new(
        id.clone(),
        "019c0000-0000-7000-8000-00000000a002"
            .to_owned()
            .try_into()
            .unwrap(),
        None,
        MachineIdentity::new(id.clone(), Some("close-fixture")).unwrap(),
    )
    .unwrap();
    let control = saved_session_control(
        supervisor.registration_slot(),
        Arc::new(UnmaterializedThreadHolder::new()),
        "codex-acp.sock".to_owned().try_into().unwrap(),
        NativeControlBackend {
            endpoint: serde_json::from_value(json!({"serviceId":id,"endpointId":"codex-local"}))
                .unwrap(),
            gate: Default::default(),
            codex_home: Default::default(),
        },
        Some(supervisor.as_ref()),
        Some(supervisor.services.owner_hub.clone()),
        supervisor.services.clock.clone(),
    );
    ConversationOperations::new(
        identity,
        Some(supervisor.clone()),
        Some(supervisor.services.fixture_store.clone()),
        None,
        EndpointDirectory::new(id),
    )
    .with_saved_session_control(control)
}
