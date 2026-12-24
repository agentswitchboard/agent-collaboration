//! Compose the broker from the same enrollment, store, feed and clock as this Host.
use collaboration_protocol::{ProviderKind, UuidIdentity};
use router_clock::RuntimeClock;
use std::{io, path::Path, sync::Arc};
use switchboard_machine_core_store::{MACHINE_LOCAL_DATABASE, MachineLocalStore};
use switchboard_router_broker::{
    authority_projection::AuthorityProjectionHub,
    broker_transport::{BrokerServer, BrokerSocketPaths, MacOsPeerAuthenticator},
    daemon_mcp_listener::DaemonMcpUnixListener,
    daemon_peer_registry::DaemonPeerRegistry,
    local_enrollment::LocalEnrollmentInfo,
    person_mint::PersonMintService,
    session_binding::SessionBindingHub,
};
use switchboard_session_registration::StoredSessionReadDirectory;
use tokio::sync::Mutex;

/// The endpoints a Host publishes sessions under, in the order a local peer is told them.
const CANONICAL_ENDPOINT_IDS: [&str; 4] = [
    ProviderKind::ClaudeCode.canonical_endpoint_id(),
    "codex-local",
    ProviderKind::Antigravity.canonical_endpoint_id(),
    ProviderKind::Cursor.canonical_endpoint_id(),
];

pub(super) struct BoundBroker {
    pub(super) authority: Arc<AuthorityProjectionHub>,
    pub(super) store: Arc<Mutex<MachineLocalStore>>,
    pub(super) server: BrokerServer,
    pub(super) mcp: DaemonMcpUnixListener,
    pub(super) bindings: Arc<SessionBindingHub>,
}
pub(super) struct BrokerServing {
    pub(super) bound: BoundBroker,
    pub(super) directory: Arc<StoredSessionReadDirectory>,
}

pub(super) async fn bind_broker(
    root: &Path,
    enrollment: &super::session_read_composition::ReadEnrollment,
    service_id: &UuidIdentity,
    clock: Arc<dyn RuntimeClock>,
) -> io::Result<Option<BoundBroker>> {
    let Some(person) = enrollment.owner.as_ref() else {
        return Ok(None);
    };
    #[cfg(debug_assertions)]
    let auth = MacOsPeerAuthenticator::for_debug();
    #[cfg(not(debug_assertions))]
    let auth = MacOsPeerAuthenticator::for_release();
    let auth = Arc::new(auth);
    let paths = BrokerSocketPaths::for_router_root(root)?;
    let store = Arc::new(Mutex::new(
        MachineLocalStore::open(&root.join(MACHINE_LOCAL_DATABASE))
            .await
            .map_err(io::Error::other)?,
    ));
    let registry = Arc::new(
        DaemonPeerRegistry::new(
            enrollment.machine.clone(),
            enrollment
                .organization
                .parse()
                .map_err(|_| io::Error::other("invalid broker organization"))?,
            clock.clone(),
            Box::new(store.clone()),
        )
        .map_err(|_| io::Error::other("invalid broker enrollment"))?,
    );
    let bindings = Arc::new(SessionBindingHub::new(&registry));
    let authority = Arc::new(AuthorityProjectionHub::new(
        enrollment.machine.clone(),
        person.clone(),
    ));
    let root = root.to_owned();
    let organization = enrollment.organization.parse().map_err(io::Error::other)?;
    let person = person.as_str().parse().map_err(io::Error::other)?;
    let deployment = enrollment.deployment.clone();
    let mint_clock = clock.clone();
    let mint = tokio::task::spawn_blocking(move || {
        PersonMintService::for_enrollment(&root, organization, person, deployment, mint_clock)
    })
    .await
    .map_err(io::Error::other)?;
    let local_enrollment = LocalEnrollmentInfo {
        machine_id: enrollment
            .machine
            .as_str()
            .parse()
            .map_err(io::Error::other)?,
        organization_id: organization,
        person_id: person,
        service_id: String::from(service_id.clone())
            .parse()
            .map_err(io::Error::other)?,
        endpoint_ids: CANONICAL_ENDPOINT_IDS.map(str::to_owned).to_vec(),
        person_link_url: mint.person_link_url().map(str::to_owned),
    };
    let server = BrokerServer::bind(
        &paths,
        auth.clone(),
        authority.clone(),
        registry,
        Arc::new(mint),
        bindings.clone(),
        local_enrollment,
    )?;
    let mcp = DaemonMcpUnixListener::bind(&paths, auth, clock)?;
    Ok(Some(BoundBroker {
        authority,
        store,
        server,
        mcp,
        bindings,
    }))
}
