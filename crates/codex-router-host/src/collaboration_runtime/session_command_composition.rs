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
use workspace_ids::{MachineId, RouterRunId};

use crate::session_command_adapter::HostSessionCommandAdapter;
use crate::session_command_turn_ends::turn_end_channel;

/// The provider side the command owner drives: present only when managed providers run.
pub(super) struct CommandProviders {
    pub(super) supervisor: Arc<crate::ExternalProviderSupervisor>,
    pub(super) hub: Arc<ProviderSessionEventHub>,
    pub(super) delivery: Arc<crate::ProviderAcpDeliveryRoute>,
    pub(super) store: Arc<Mutex<ProviderOperationStore>>,
}

/// What the read composition shares with the command owner.
pub(super) struct CommandInputs {
    pub(super) providers: CommandProviders,
    pub(super) writer: Arc<SessionLogWriter>,
    pub(super) directory: Arc<dyn ReadSessionDirectory>,
    pub(super) gate: Arc<RevocationGate>,
    pub(super) machine_id: MachineId,
    pub(super) router_run_id: RouterRunId,
    pub(super) local_owner: ProviderIdentity,
    pub(super) clock: Arc<dyn RuntimeClock>,
    pub(super) shutdown: CancellationToken,
}

/// The command owner, with its title publisher and turn-end watches running until shutdown.
pub(super) fn compose_session_commands(inputs: CommandInputs) -> SessionCommandService {
    let (turn_ends, turn_end_requests) = turn_end_channel();
    let adapter = Arc::new(HostSessionCommandAdapter {
        supervisor: inputs.providers.supervisor,
        hub: inputs.providers.hub,
        store: inputs.providers.store,
        ownership: inputs.providers.delivery.ownership_check(),
        local_owner: inputs.local_owner,
        turn_ends,
    });
    let service = SessionCommandService::new(CommandServiceParts {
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
    });
    tokio::spawn(service.clone().run_title_publisher(inputs.shutdown.clone()));
    tokio::spawn(turn_end_requests.run(service.clone(), inputs.writer, inputs.shutdown));
    service
}
