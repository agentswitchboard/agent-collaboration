//! Assembles the session read tools' serving (`mac-cutover/DEL-15`): the read service over the
//! session log, the stored read directory, the Mac's approval disclosure, the ticket authority
//! gate's release barrier, read-credential admission and the saved-load port. Construction and
//! injection only (R004): every rule lives in the crate that owns it.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use collaboration_mcp::{
    ReadConnectionPool, ReaderPoolLimits, SavedLoad, SavedSessionLoads, SessionReadAdmission,
    SessionReadServing,
};
use collaboration_protocol::{ProviderIdentity, SessionRef};
use router_clock::RuntimeClock;
use switchboard_credentials_store::{CredentialsStore, StoredEnrollmentRowMetadata};
use switchboard_session_events::SessionLogWriter;
use switchboard_session_read_service::{ReadLimits, ReadServiceParts, SessionReadService};
use switchboard_session_registration::{
    LiveSessions, MacApprovalWaitDisclosure, StoredSessionReadDirectory,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_ticket_authority::{FeedBinding, LocalOwnerProofVerifier, TicketAuthorityGate};
use tokio::sync::Mutex;
use workspace_ids::{MachineId, RouterRunId, SessionId};

use crate::ExternalProviderSupervisor;

/// What the Host fixes once per Host start for the read serving (Lead decision G11): the local
/// owner proof verifier of the Host's one key, and the run the read positions are minted in.
#[derive(Clone)]
pub(crate) struct SessionReadHostFacts {
    pub(crate) local_owner_proofs: LocalOwnerProofVerifier,
    pub(crate) router_run_id: RouterRunId,
}

impl SessionReadHostFacts {
    /// One run id per Host start, minted from the Host's injected clock.
    pub(crate) fn mint(
        local_owner_proofs: LocalOwnerProofVerifier,
        clock: &dyn RuntimeClock,
    ) -> Result<Self, workspace_ids::IdValidationError> {
        let now = clock.utc_now();
        let seconds = u64::try_from(now.timestamp()).unwrap_or_default();
        let run = uuid::Uuid::new_v7(uuid::Timestamp::from_unix(
            uuid::NoContext,
            seconds,
            now.timestamp_subsec_nanos(),
        ));
        Ok(Self {
            local_owner_proofs,
            router_run_id: RouterRunId::try_from(run.to_string())?,
        })
    }
}

/// The Host's live sessions: a session a managed provider's owner holds in this run is running.
struct SupervisorLiveSessions(Option<Arc<ExternalProviderSupervisor>>);

impl LiveSessions for SupervisorLiveSessions {
    /// Running means the session's owner holds it live: an owner outlives its session's
    /// close, and a session still loading or not loaded has no agent program to watch.
    fn is_running(&self, target: &SessionRef) -> bool {
        self.0.as_ref().is_some_and(|supervisor| {
            supervisor
                .owner_session_snapshot(target)
                .is_some_and(|snapshot| {
                    matches!(
                        snapshot.lifecycle,
                        provider_session_machines::session_lifecycle_machine::SessionLifecycle::Live { .. }
                    )
                })
        })
    }
}

/// The saved-load port over the stored read directory (Lead decision G10).
struct DirectorySavedLoads(Arc<StoredSessionReadDirectory>);

impl SavedSessionLoads for DirectorySavedLoads {
    fn saved_load<'call>(
        &'call self,
        session_id: &'call SessionId,
    ) -> Pin<Box<dyn Future<Output = Option<SavedLoad>> + Send + 'call>> {
        Box::pin(async move {
            self.0
                .saved_session(session_id)
                .await
                .map(|record| SavedLoad {
                    target: record.target,
                    working_directory: record.working_directory,
                    requested_policy: record.requested_policy,
                })
        })
    }
}

/// Everything the serving is assembled from.
pub(super) struct SessionReadInputs {
    pub(super) registrations: switchboard_message_system::RegisteredLinkWatcher,
    pub(super) enrollment: Option<ReadEnrollment>,
    /// `None` when the Host was started without them (test and debug runtimes).
    pub(super) facts: Option<SessionReadHostFacts>,
    pub(super) ticket_authority: Arc<TicketAuthorityGate>,
    pub(super) session_log: Arc<SessionLogWriter>,
    pub(super) provider_store: Option<Arc<Mutex<ProviderOperationStore>>>,
    pub(super) credentials: Arc<Mutex<CredentialsStore>>,
    pub(super) supervisor: Option<Arc<ExternalProviderSupervisor>>,
    pub(super) owner_human_id: Option<message_board::HumanId>,
    pub(super) clock: Arc<dyn RuntimeClock>,
    /// The provider side the command owner drives; `None` when managed providers do not run.
    pub(super) command_providers: Option<super::session_command_composition::CommandProviders>,
    pub(super) shutdown: tokio_util::sync::CancellationToken,
}

/// The session read serving, and the command owner beside it when managed providers run.
pub(super) struct SessionServing {
    pub(super) directory: Arc<StoredSessionReadDirectory>,
    pub(super) read: SessionReadServing,
    pub(super) commands: Option<super::session_command_composition::SessionCommandRuntime>,
}

pub(super) struct ReadEnrollment {
    pub(super) machine: MachineId,
    pub(super) organization: String,
    pub(super) owner: Option<workspace_ids::PersonId>,
    pub(super) deployment: String,
}

/// The enrolled machine and organization the reads are served for, fixed for this Host's
/// lifetime (Lead decision G11): `None` when this Mac is not enrolled at Host start.
pub(super) async fn enrolled_machine(
    credentials: &Mutex<CredentialsStore>,
) -> Option<ReadEnrollment> {
    match credentials
        .lock()
        .await
        .read_any_enrollment_metadata()
        .await
    {
        Ok(Some((
            machine_id,
            StoredEnrollmentRowMetadata::Active {
                organization_id,
                owner_person_id,
                deployment,
                ..
            },
        ))) => Some(ReadEnrollment {
            machine: machine_id,
            organization: organization_id,
            owner: owner_person_id,
            deployment,
        }),
        Ok(_) => None,
        Err(error) => {
            tracing::warn!(%error, "enrollment unreadable; session read tools are not served");
            None
        }
    }
}

/// The session read serving, or `None` when the Host has no read facts, this Mac is not
/// enrolled at Host start, keeps no session store, or has no resolved owner to answer saved
/// loads for.
pub(super) async fn compose_session_read(inputs: SessionReadInputs) -> Option<SessionServing> {
    let facts = inputs.facts?;
    let ReadEnrollment {
        machine: machine_id,
        organization: organization_id,
        owner,
        ..
    } = inputs.enrollment?;
    let Some(provider_store) = inputs.provider_store else {
        tracing::warn!("provider operation storage unavailable; session read tools are not served");
        return None;
    };
    let Some(owner_human_id) = inputs.owner_human_id else {
        tracing::warn!("owner identity unresolved; session read tools are not served");
        return None;
    };
    let binding = match FeedBinding::router(&organization_id, &machine_id) {
        Ok(binding) => binding,
        Err(error) => {
            tracing::warn!(%error, "enrollment names no ticket feed; session read tools are not served");
            return None;
        }
    };
    let directory = Arc::new(StoredSessionReadDirectory::new(
        provider_store,
        inputs.credentials,
        Arc::new(SupervisorLiveSessions(inputs.supervisor)),
    ));
    let limits = ReadLimits::default();
    let local_owner = ProviderIdentity::Human {
        human_id: owner_human_id,
    };
    let commands = inputs.command_providers.map(|providers| {
        super::session_command_composition::compose_for_owner(
            super::session_command_composition::CommandInputs {
                providers,
                writer: Arc::clone(&inputs.session_log),
                directory: Arc::clone(&directory) as _,
                gate: Arc::clone(inputs.ticket_authority.gate()),
                machine_id: machine_id.clone(),
                router_run_id: facts.router_run_id.clone(),
                local_owner: local_owner.clone(),
                clock: Arc::clone(&inputs.clock),
                shutdown: inputs.shutdown,
            },
            owner,
            Some(inputs.registrations),
        )
    });
    let service = SessionReadService::with_waiting_reasons(
        ReadServiceParts {
            writer: inputs.session_log,
            directory: Arc::clone(&directory) as _,
            disclosure: Arc::new(MacApprovalWaitDisclosure),
            gate: Arc::clone(inputs.ticket_authority.gate()),
            clock: Arc::clone(&inputs.clock),
            machine_id: machine_id.clone(),
            router_run_id: facts.router_run_id,
            limits,
        },
        commands
            .as_ref()
            .map(|runtime| Arc::new(runtime.service().clone()) as _),
    );
    // Each logical reader keeps its own connection, unused ones for no longer than a pin
    // lasts, and no more readers than the Router holds pins in all (Reviewer R2 F1).
    let readers = Arc::new(ReadConnectionPool::new(
        service,
        machine_id.clone(),
        Arc::clone(&inputs.clock),
        ReaderPoolLimits {
            idle_after: limits.pin_lifetime,
            readers: limits.pins_total,
        },
    ));
    Some(SessionServing {
        directory: directory.clone(),
        read: SessionReadServing {
            admission: SessionReadAdmission::new(
                inputs.ticket_authority,
                binding,
                facts.local_owner_proofs,
                machine_id,
                inputs.clock,
            ),
            readers,
            loads: Arc::new(DirectorySavedLoads(directory)),
            local_owner,
            // `/mcp/session` serves the command tools from the same command owner the Host
            // stops at shutdown (mac-cutover/DEL-16).
            commands: commands.as_ref().map(|runtime| runtime.service().clone()),
        },
        commands,
    })
}
