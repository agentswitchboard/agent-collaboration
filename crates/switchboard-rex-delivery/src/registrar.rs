//! Ties an admitted chat to the Rex pane it runs in, on the word of the operating system and of
//! Rex, never on the word of the caller alone.
use crate::{
    binding_registry::RexBindingRegistry,
    domain::{
        RexBlockId, RexInteractiveHarness, RexServerUri, RexUnavailableReason as Failure,
        VerifiedRexBinding, VerifiedRexTarget,
    },
    ports::{AdmittedSessionLookupPort, ProcessIncarnationPort, RexDeliveryPort},
};
use router_clock::RuntimeClock;
use std::sync::Arc;
use workspace_ids::SessionRef;

#[derive(Clone)]
pub struct RexServices {
    pub registry: RexBindingRegistry,
    pub delivery: Arc<dyn RexDeliveryPort>,
    pub process: Arc<dyn ProcessIncarnationPort>,
    pub admission: Arc<dyn AdmittedSessionLookupPort>,
    pub clock: Arc<dyn RuntimeClock>,
}
#[derive(Clone)]
pub struct RexBindingRegistrar {
    pub services: RexServices,
    /// While messages to Rex are switched off, a chat that asks is remembered, and Rex is asked
    /// nothing.
    pub enabled: bool,
}
pub struct RexBindRequest<'a> {
    pub session: SessionRef,
    pub harness: RexInteractiveHarness,
    pub server: &'a str,
    pub block: &'a str,
    pub peer_uid: u32,
    pub peer_pid: i32,
}
impl RexBindingRegistrar {
    /// Binds the chat to its pane, or leaves a binding alone that still holds. A chat that asks
    /// from Rex and is not bound is remembered with the reason.
    pub async fn bind(&self, request: RexBindRequest<'_>) -> Result<(), Failure> {
        let services = &self.services;
        let session = request.session.clone();
        if request.peer_uid != services.process.owner_uid() || request.peer_pid <= 0 {
            return Err(Failure::InvalidPeer);
        }
        // First, because the command that asks may end at any moment.
        let ancestors = services.process.with_ancestors(request.peer_pid).await;
        if self.still_holds(&request, &ancestors).await {
            return Ok(());
        }
        match services
            .admission
            .is_admitted_interactive_session(&session, request.harness)
            .await
        {
            Ok(true) => {}
            Ok(false) => return Err(Failure::NotAdmitted),
            Err(_) => return Err(Failure::AdmissionUnknown),
        }
        let checked = if self.enabled {
            self.check_pane(&request, &ancestors).await
        } else {
            Err(Failure::FeatureDisabled)
        };
        match checked {
            Ok(binding) => {
                services.registry.bind(session, binding).await;
                Ok(())
            }
            Err(reason) => {
                services.registry.refuse(session, reason);
                Err(reason)
            }
        }
    }

    /// The same pane and the same run of the program, in which the caller runs. Rex ends its
    /// panes' programs when it restarts, so this needs no question to Rex.
    async fn still_holds(&self, request: &RexBindRequest<'_>, ancestors: &[i32]) -> bool {
        let services = &self.services;
        let Some(live) = services.registry.get(&request.session) else {
            return false;
        };
        live.harness == request.harness
            && live.target.server.uri == request.server
            && live.target.rex_block_id.as_str() == request.block
            && ancestors.contains(&live.harness_pid)
            && services
                .process
                .started_at_ms(live.harness_pid)
                .await
                .is_some_and(|start| start.abs_diff(live.harness_started_at_ms) <= 1000)
    }

    async fn check_pane(
        &self,
        request: &RexBindRequest<'_>,
        ancestors: &[i32],
    ) -> Result<VerifiedRexBinding, Failure> {
        let services = &self.services;
        let owner_uid = services.process.owner_uid();
        let target = VerifiedRexTarget {
            server: RexServerUri::parse(request.server)
                .ok_or(Failure::ProtocolError("REX_SERVER"))?,
            rex_block_id: RexBlockId::parse(request.block)
                .ok_or(Failure::ProtocolError("REX_BLOCK"))?,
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
            .ok_or(Failure::ChatNotInPane)?;
        if fg.pid <= 0 || fg.user_id != owner_uid || !request.harness.accepts(&fg) {
            return Err(Failure::OtherProgramInPane);
        }
        if !ancestors.contains(&fg.pid) {
            return Err(Failure::ChatNotInPane);
        }
        let harness_started_at_ms = services
            .process
            .started_at_ms(fg.pid)
            .await
            .ok_or(Failure::ChatNotInPane)?;
        let now = services.clock.utc_now();
        let timestamp = uuid::Timestamp::from_unix(
            uuid::ContextV7::new(),
            now.timestamp()
                .try_into()
                .map_err(|_| Failure::ProtocolError("clock"))?,
            now.timestamp_subsec_nanos(),
        );
        Ok(VerifiedRexBinding {
            binding_id: uuid::Uuid::new_v7(timestamp),
            target,
            harness: request.harness,
            rex_session_id,
            rex_instance_id,
            harness_pid: fg.pid,
            harness_started_at_ms,
            program_name: fg.name,
            owner_uid,
            bound_at_ms: now.timestamp_millis(),
        })
    }
}
