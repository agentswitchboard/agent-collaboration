//! Assembles the command owner (`session-stream/DEL-15`, M19, M21) beside the session read
//! serving, from the same log writer, read directory, release gate, machine and run, so
//! `mac-cutover/DEL-16` only mounts its MCP tools. Construction and injection only (R004).

use std::sync::Arc;

use collaboration_protocol::ProviderIdentity;
use router_clock::RuntimeClock;
use switchboard_session_command_service::{
    CommandLimits, CommandServiceParts, NoCommandSteps, SessionCommandService,
};
use switchboard_session_events::{ProviderSessionEventHub, SessionLogWriter};
use switchboard_session_read_service::{ReadSessionDirectory, RevocationGate};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use workspace_ids::{MachineId, RouterRunId};

use crate::session_command_adapter::HostSessionCommandAdapter;
use switchboard_session_command_service::turn_end_channel;

/// The provider side the command owner drives: present only when managed providers run.
pub struct CommandProviders {
    pub accounts: Option<switchboard_session_command_service::AccountSwitchRuntime>,
    pub supervisor: Arc<crate::ExternalProviderSupervisor>,
    pub hub: Arc<ProviderSessionEventHub>,
    pub delivery: Arc<crate::ProviderAcpDeliveryRoute>,
    pub store: Arc<Mutex<ProviderOperationStore>>,
}

/// What the read composition shares with the command owner.
pub struct CommandInputs {
    pub providers: CommandProviders,
    pub writer: Arc<SessionLogWriter>,
    pub directory: Arc<dyn ReadSessionDirectory>,
    pub gate: Arc<RevocationGate>,
    pub machine_id: MachineId,
    pub router_run_id: RouterRunId,
    pub local_owner: ProviderIdentity,
    pub clock: Arc<dyn RuntimeClock>,
    pub shutdown: CancellationToken,
}

/// The command owner and the tasks that serve it. It holds the provider supervisor, hub and
/// store through its adapter, so the Host stops it before it releases them.
pub struct SessionCommandRuntime {
    #[cfg(test)]
    pub(super) watches: switchboard_session_command_service::TurnEndWatches,
    service: SessionCommandService,
    tasks: TaskTracker,
    stop: CancellationToken,
}

impl SessionCommandRuntime {
    #[must_use]
    pub fn service(&self) -> &SessionCommandService {
        &self.service
    }

    /// Stops the title publisher and every turn-end and agent-output watch, waits for them,
    /// and lets the command owner and its adapter go.
    pub async fn stop(self) {
        self.stop.cancel();
        self.service.stop_forks().await;
        self.tasks.close();
        self.tasks.wait().await;
    }
}

/// The command owner, with its title publisher and turn-end and agent-output watches running
/// until it stops or the Host shuts down.
#[cfg(any(test, feature = "test-support"))]
#[must_use]
pub fn compose_session_commands(inputs: CommandInputs) -> SessionCommandRuntime {
    compose_for_owner(inputs, None, None)
}

pub(super) fn compose_for_owner(
    inputs: CommandInputs,
    owner_person: Option<workspace_ids::PersonId>,
    registrations: Option<switchboard_message_system::RegisteredLinkWatcher>,
) -> SessionCommandRuntime {
    let (turn_ends, turn_end_requests) = turn_end_channel();
    // The hub's typed items carry the agent's output a placed prompt is seen at (R62).
    let store = Arc::new(switchboard_session_store::SharedSessionStore::new(
        inputs.providers.store.clone(),
    ));
    let hub = Arc::new(collaboration_service::JoinedSessionEventHub::new(
        inputs.providers.hub,
        store.clone(),
    ));
    let turn_end_requests = turn_end_requests.with_agent_output(hub.clone());
    #[cfg(test)]
    let watches = turn_ends.clone();
    let adapter = Arc::new(HostSessionCommandAdapter {
        owner_person,
        supervisor: inputs.providers.supervisor,
        hub,
        store,
        restore_store: inputs.providers.store,
        ownership: inputs.providers.delivery.ownership_check(),
        local_owner: inputs.local_owner,
        turn_ends,
    });
    let stop = inputs.shutdown.child_token();
    let service = SessionCommandService::with_shutdown(
        CommandServiceParts {
            writer: Arc::clone(&inputs.writer),
            directory: inputs.directory,
            gate: inputs.gate,
            agent: Arc::clone(&adapter) as _,
            central: adapter as _,
            clock: inputs.clock,
            machine_id: inputs.machine_id,
            router_run_id: inputs.router_run_id,
            limits: CommandLimits::default(),
            steps: Arc::new(NoCommandSteps),
        },
        stop.clone(),
    );
    let tasks = TaskTracker::new();
    if let Some(accounts) = inputs.providers.accounts {
        accounts.install(&service);
        tasks.spawn(service.clone().recover_switches(stop.clone()));
    }
    let (notify, reconnects) = tokio::sync::watch::channel(());
    if let Some(registrations) = registrations {
        tasks.spawn(registrations.forward_reconnects(notify, stop.clone().cancelled_owned()));
    }
    tasks.spawn(
        service
            .clone()
            .run_title_publisher(stop.clone(), reconnects),
    );
    tasks.spawn(service.clone().run_stage_sweeper(stop.clone()));
    tasks.spawn(turn_end_requests.run(service.clone(), inputs.writer, stop.clone(), tasks.clone()));
    SessionCommandRuntime {
        #[cfg(test)]
        watches,
        service,
        tasks,
        stop,
    }
}
