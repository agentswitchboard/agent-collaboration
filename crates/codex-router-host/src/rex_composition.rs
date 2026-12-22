//! Bind the local operator and delivery worker to the same enrollment and shutdown.
use crate::external_provider_supervisor::NoticeCredentials;
use std::{
    io,
    path::Path,
    sync::{Arc, OnceLock, Weak},
};
use switchboard_message_custody::fallback_nudge::FallbackNudgePort;
use switchboard_rex_delivery::{
    cli_adapter::CliRexDeliveryAdapter,
    domain::{RexFallbackConfig, RexInteractiveHarness},
    ports::{AdmittedSessionLookupError, AdmittedSessionLookupPort, BoxFuture},
    ps_incarnation::PsProcessIncarnationAdapter,
    registrar::{RexBindingRegistrar, RexServices},
    worker::RexFallbackNudgeWorker,
};
use switchboard_session_registration::{InteractiveHarness, InteractiveSessionCredentials};
use workspace_ids::{MachineId, SessionRef};

struct LocalAdmission {
    sessions: Weak<OnceLock<InteractiveSessionCredentials>>,
    store: NoticeCredentials,
}
impl AdmittedSessionLookupPort for LocalAdmission {
    fn is_admitted_interactive_session<'a>(
        &'a self,
        session: &'a SessionRef,
        harness: RexInteractiveHarness,
    ) -> BoxFuture<'a, Result<bool, AdmittedSessionLookupError>> {
        Box::pin(async move {
            let sessions = self.sessions.upgrade().ok_or(AdmittedSessionLookupError)?;
            if !sessions
                .get()
                .ok_or(AdmittedSessionLookupError)?
                .holds_active_credential(&session.session_id)
                .await
                .map_err(|_| AdmittedSessionLookupError)?
            {
                return Ok(false);
            }
            let credential = self
                .store
                .get()
                .ok_or(AdmittedSessionLookupError)?
                .lock()
                .await
                .lookup_session_credential_by_agent_session_id(&session.session_id)
                .await
                .map_err(|_| AdmittedSessionLookupError)?;
            let expected = match harness {
                RexInteractiveHarness::Antigravity => InteractiveHarness::Antigravity,
                RexInteractiveHarness::Claude => InteractiveHarness::Claude,
                RexInteractiveHarness::Codex => InteractiveHarness::Codex,
                RexInteractiveHarness::Cursor => InteractiveHarness::Cursor,
            };
            Ok(credential.is_some_and(|c| {
                c.machine_id == session.machine_id
                    && c.agent_program.as_str() == expected.as_str()
                    && c.endpoint_id == expected.endpoint_id()
            }))
        })
    }
}

#[derive(Clone)]
pub(crate) struct RexHostBinding {
    pub(crate) machine: MachineId,
    pub(crate) registrar: RexBindingRegistrar,
    pub(crate) fallback: Arc<dyn FallbackNudgePort>,
}
pub(crate) fn compose_rex(
    root: &Path,
    machine: Option<&MachineId>,
    sessions: Weak<OnceLock<InteractiveSessionCredentials>>,
    store: NoticeCredentials,
    clock: Arc<dyn router_clock::RuntimeClock>,
    shutdown: tokio_util::sync::CancellationToken,
) -> io::Result<Option<RexHostBinding>> {
    let config = crate::router_settings::read_router_settings_section::<RexFallbackConfig>(
        root,
        crate::RouterSettingsSection::RexFallback,
    )
    .map_err(io::Error::other)?
    .value
    .unwrap_or_default();
    let Some(machine) = machine.filter(|_| config.enabled) else {
        return Ok(None);
    };
    let services = RexServices {
        registry: Default::default(),
        delivery: Arc::new(CliRexDeliveryAdapter::new(
            clock.clone(),
            config.rex_binary_path.clone(),
            std::env::home_dir(),
        )),
        process: Arc::new(PsProcessIncarnationAdapter(clock.clone())),
        admission: Arc::new(LocalAdmission { sessions, store }),
        clock,
    };
    let (fallback, worker) = RexFallbackNudgeWorker::new(services.clone(), config);
    tokio::spawn(worker.run(shutdown));
    Ok(Some(RexHostBinding {
        machine: machine.clone(),
        registrar: RexBindingRegistrar(services),
        fallback,
    }))
}

#[cfg(test)]
#[path = "rex_composition_test.rs"]
mod tests;
