//! A binding belongs to this Host lifetime. A stale check can only retire its own incarnation.
use crate::{
    domain::{
        RexBlockId, RexInteractiveHarness, RexServerUri, RexUnavailableReason as Failure,
        VerifiedRexBinding, VerifiedRexTarget,
    },
    ports::{AdmittedSessionLookupPort, ProcessIncarnationPort, RexDeliveryPort},
};
use router_clock::RuntimeClock;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use workspace_ids::SessionRef;

#[derive(Clone, Default)]
pub struct RexBindingRegistry(Arc<Mutex<BTreeMap<SessionRef, VerifiedRexBinding>>>);
impl RexBindingRegistry {
    pub fn get(&self, session: &SessionRef) -> Option<VerifiedRexBinding> {
        self.0.lock().ok()?.get(session).cloned()
    }
    pub(crate) fn invalidate(&self, session: &SessionRef, id: uuid::Uuid) {
        if let Ok(mut bindings) = self.0.lock()
            && bindings.get(session).is_some_and(|b| b.binding_id == id)
        {
            bindings.remove(session);
        }
    }
}
#[derive(Clone)]
pub struct RexServices {
    pub registry: RexBindingRegistry,
    pub delivery: Arc<dyn RexDeliveryPort>,
    pub process: Arc<dyn ProcessIncarnationPort>,
    pub admission: Arc<dyn AdmittedSessionLookupPort>,
    pub clock: Arc<dyn RuntimeClock>,
}
#[derive(Clone)]
pub struct RexBindingRegistrar(pub RexServices);
pub struct RexBindRequest<'a> {
    pub session: SessionRef,
    pub harness: RexInteractiveHarness,
    pub server: &'a str,
    pub block: &'a str,
    pub peer_uid: u32,
    pub peer_pid: i32,
}
impl RexBindingRegistrar {
    pub async fn bind(&self, request: RexBindRequest<'_>) -> Result<(), Failure> {
        let services = &self.0;
        let owner_uid = services.process.owner_uid();
        if request.peer_uid != owner_uid || request.peer_pid <= 0 {
            return Err(Failure::InvalidPeer);
        }
        if !services
            .admission
            .is_admitted_interactive_session(&request.session, request.harness)
            .await
            .unwrap_or(false)
        {
            return Err(Failure::NotAdmitted);
        }
        let target = VerifiedRexTarget {
            server: RexServerUri::parse(request.server).ok_or(Failure::ProtocolError)?,
            rex_block_id: RexBlockId::parse(request.block).ok_or(Failure::ProtocolError)?,
        };
        let (rex_instance_id, uid) = services.delivery.server_status(&target).await?;
        if uid != owner_uid {
            return Err(Failure::InvalidPeer);
        }
        let rex_session_id = services.delivery.inspect(&target).await?;
        let fg = services
            .delivery
            .process(&target)
            .await?
            .ok_or(Failure::InvalidPeer)?;
        if fg.pid <= 0
            || fg.user_id != owner_uid
            || !request.harness.accepts(&fg.name, fg.script.as_deref())
            || !services
                .process
                .is_same_or_descendant(request.peer_pid, fg.pid)
                .await
        {
            return Err(Failure::InvalidPeer);
        }
        let harness_started_at_ms = services
            .process
            .started_at_ms(fg.pid)
            .await
            .ok_or(Failure::InvalidPeer)?;
        let now = services.clock.utc_now();
        let timestamp = uuid::Timestamp::from_unix(
            uuid::ContextV7::new(),
            now.timestamp()
                .try_into()
                .map_err(|_| Failure::ProtocolError)?,
            now.timestamp_subsec_nanos(),
        );
        let binding = VerifiedRexBinding {
            binding_id: uuid::Uuid::new_v7(timestamp),
            target,
            harness: request.harness,
            rex_session_id,
            rex_instance_id,
            harness_pid: fg.pid,
            harness_started_at_ms,
            owner_uid,
            bound_at_ms: now.timestamp_millis(),
        };
        services
            .registry
            .0
            .lock()
            .map_err(|_| Failure::NoBinding)?
            .insert(request.session, binding);
        Ok(())
    }
}
