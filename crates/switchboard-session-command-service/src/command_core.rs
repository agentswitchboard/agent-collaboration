//! What every command shares: the parts the Host gives, the one owner per session that decides
//! commands one at a time (M19, R69), admission check 1 (R70, D43), and the forced saves.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use router_clock::RuntimeClock;
use switchboard_session_calls::{ReadContractVersion, UnavailableReason};
use switchboard_session_events::{SessionLogCommitFailure, SessionLogWriter};
use switchboard_session_log::{
    NewSessionLogEvent, SessionLogEventPayload, SessionLogHead, SessionLogIdMint, SessionLogKey,
};
use switchboard_session_payloads::{Sha256Hex, StageId, TurnId};
use switchboard_session_ports::{VerifiedReadPrincipal, WorkspaceSessionPermission};
use switchboard_session_read_service::{
    ReadSessionDirectory, ReleaseFence, RevocationGate, authorize_session_for,
};
use workspace_ids::{MachineId, PersonId, RouterRunId, SessionReadAddress};

use crate::agent_output_correlation::AgentOutputCorrelation;
use crate::command_ports::{CentralSessionCommandPort, CommandAgentPort};
use crate::command_steps::{CommandStep, CommandStepProbe};
use crate::command_values::Stage;
pub(crate) use crate::owner_state_machine::AfterStop;
use crate::owner_state_machine::{GateEvent, OwnerGateMachine};
use crate::stage_reservations::StageReservations;

/// The bounds the owner keeps (A20, A21, A22).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CommandLimits {
    /// A20: waiting entries per session.
    pub max_waiting_entries: usize,
    /// A20: encoded bytes of waiting prompts per session; a body kept by reference counts its
    /// full length.
    pub max_waiting_bytes: usize,
    /// A20: encoded bytes of waiting prompts across every session.
    pub max_waiting_bytes_global: usize,
    /// A21: how old a named idle state may be for an explicit start.
    pub idle_state_lifetime: Duration,
    /// The most bytes one stage may reserve.
    pub max_stage_bytes: u64,
    /// The most bytes one sender's open stages may reserve together (R60, M19).
    pub max_stage_bytes_per_sender: u64,
    /// The most bytes one session's open stages may reserve together.
    pub max_stage_bytes_per_session: u64,
    /// The most bytes every open stage may reserve together.
    pub max_stage_bytes_global: u64,
    /// How long a stage lives after begin.
    pub stage_lifetime: Duration,
    /// How often expired stages are swept from every session, so an abandoned stage's room
    /// and body are given back without another call on it.
    pub stage_sweep_interval: Duration,
}

impl Default for CommandLimits {
    fn default() -> Self {
        Self {
            max_waiting_entries: switchboard_session_log::MAX_WAITING_ENTRIES,
            max_waiting_bytes: 4 * 1024 * 1024,
            max_waiting_bytes_global: 16 * 1024 * 1024,
            idle_state_lifetime: Duration::from_secs(30),
            max_stage_bytes: 64 * 1024 * 1024,
            max_stage_bytes_per_sender: 128 * 1024 * 1024,
            max_stage_bytes_per_session: 128 * 1024 * 1024,
            max_stage_bytes_global: 256 * 1024 * 1024,
            stage_lifetime: Duration::from_secs(10 * 60),
            stage_sweep_interval: Duration::from_secs(30),
        }
    }
}

/// What the composition root gives the command owner.
pub struct CommandServiceParts {
    pub writer: Arc<SessionLogWriter>,
    pub directory: Arc<dyn ReadSessionDirectory>,
    pub gate: Arc<RevocationGate>,
    pub agent: Arc<dyn CommandAgentPort>,
    pub central: Arc<dyn CentralSessionCommandPort>,
    pub clock: Arc<dyn RuntimeClock>,
    pub machine_id: MachineId,
    pub router_run_id: RouterRunId,
    pub limits: CommandLimits,
    pub steps: Arc<dyn CommandStepProbe>,
}

/// One session's in-memory command state, held under its owner's lock. Nothing here is a
/// second record: it is lost on restart, and the log alone decides every answer after one.
#[derive(Default)]
pub(crate) struct OwnerState {
    pub(crate) gate: crate::owner_state_machine::OwnerGateState,
    /// A refused handover cannot be tried again while its atomic hand-back is unsaved.
    pub(crate) pending_hold: Option<(
        workspace_ids::RequestId,
        Vec<switchboard_session_log::SessionLogEventPayload>,
    )>,

    /// D46: stops sent once while the disk could not write, by request id.
    pub(crate) unrecorded_stops: BTreeMap<String, UnrecordedStop>,
    /// Prompts being sent in pieces, by stage id.
    pub(crate) stages: BTreeMap<String, Stage>,
    /// A release renews only the sender's entries, and only until restart.
    pub(crate) renewals: BTreeMap<String, switchboard_session_log::QueuedAuthority>,
}

impl OwnerState {
    pub(crate) fn advance_gate(&mut self, event: GateEvent) {
        self.gate = OwnerGateMachine::next_state(&self.gate, event);
    }

    pub(crate) fn clear_authority_wait(&mut self) -> bool {
        let waiting = self.gate.authority_wait.is_some();
        self.advance_gate(GateEvent::SetAuthorityWait(None));
        waiting
    }
}

/// A stop sent once while the disk could not write (D46): who sent it, what it said and the
/// turn it stopped, so its repeat gets the same answer and sends nothing, and any other request
/// under its id is refused.
pub(crate) struct UnrecordedStop {
    pub(crate) sender: PersonId,
    pub(crate) content_sha256: Sha256Hex,
    pub(crate) turn_id: TurnId,
}

struct SessionOwner {
    switches: Arc<tokio::sync::Mutex<()>>,
    commands: Arc<tokio::sync::Mutex<OwnerState>>,
    wait: tokio::sync::watch::Sender<Option<switchboard_session_read_service::PassingWait>>,
}

impl Default for SessionOwner {
    fn default() -> Self {
        Self {
            commands: Arc::default(),
            switches: Arc::default(),
            wait: tokio::sync::watch::channel(None).0,
        }
    }
}

pub(crate) struct CommandCore {
    pub(crate) accounts: std::sync::OnceLock<crate::AccountSwitchRuntime>,
    pub(crate) switch_tasks: tokio_util::task::TaskTracker,
    pub(crate) fork_tasks: tokio_util::task::TaskTracker,
    pub(crate) fork_stop: tokio_util::sync::CancellationToken,
    pub(crate) writer: Arc<SessionLogWriter>,
    pub(crate) directory: Arc<dyn ReadSessionDirectory>,
    pub(crate) gate: Arc<RevocationGate>,
    pub(crate) agent: Arc<dyn CommandAgentPort>,
    pub(crate) central: Arc<dyn CentralSessionCommandPort>,
    pub(crate) clock: Arc<dyn RuntimeClock>,
    pub(crate) machine_id: MachineId,
    pub(crate) router_run_id: RouterRunId,
    pub(crate) limits: CommandLimits,
    pub(crate) steps: Arc<dyn CommandStepProbe>,
    pub(crate) ids: SessionLogIdMint,
    /// Placed prompts awaiting the agent's answering output (R62).
    pub(crate) outputs: AgentOutputCorrelation,
    /// The room every open stage holds (R60, M19).
    pub(crate) stage_reservations: StageReservations,
    pub(crate) unpublished_title: tokio::sync::Notify,
    pub(crate) last_skipped_titles: Mutex<switchboard_session_log::SkippedTitles>,
    owners: Mutex<BTreeMap<SessionLogKey, SessionOwner>>,
}

/// A command for a session the caller may act on, admitted in the one order.
#[derive(Clone)]
pub(crate) struct Admitted {
    pub(crate) generation: workspace_ids::AttachmentGeneration,
    pub(crate) log_key: SessionLogKey,
    pub(crate) head: SessionLogHead,
    pub(crate) fence: ReleaseFence,
    pub(crate) person: PersonId,
}

/// Why a command was not admitted. `Refused` is the same for every reason and writes nothing.
pub(crate) enum NotAdmitted {
    Refused,
    Unavailable(UnavailableReason),
}

/// The permissions each kind of call needs (D43, R76, R79).
pub(crate) const DRIVE: &[WorkspaceSessionPermission] =
    &[WorkspaceSessionPermission::DriveSessions];
pub(crate) const READ: &[WorkspaceSessionPermission] = &[WorkspaceSessionPermission::ReadSessions];
pub(crate) const READ_AND_DRIVE: &[WorkspaceSessionPermission] = &[
    WorkspaceSessionPermission::ReadSessions,
    WorkspaceSessionPermission::DriveSessions,
];

impl CommandCore {
    pub(crate) fn new(
        parts: CommandServiceParts,
        fork_stop: tokio_util::sync::CancellationToken,
    ) -> Self {
        Self {
            fork_tasks: tokio_util::task::TaskTracker::new(),
            fork_stop,
            writer: parts.writer,
            directory: parts.directory,
            gate: parts.gate,
            accounts: Default::default(),
            switch_tasks: Default::default(),
            agent: parts.agent,
            central: parts.central,
            clock: parts.clock,
            machine_id: parts.machine_id,
            router_run_id: parts.router_run_id,
            limits: parts.limits,
            steps: parts.steps,
            ids: SessionLogIdMint::new(),
            outputs: AgentOutputCorrelation::default(),
            stage_reservations: StageReservations::default(),
            unpublished_title: tokio::sync::Notify::new(),
            last_skipped_titles: Mutex::default(),
            owners: Mutex::default(),
        }
    }

    pub(crate) fn now_ms(&self) -> u64 {
        u64::try_from(self.clock.utc_now().timestamp_millis()).unwrap_or(0)
    }

    /// A fresh UUIDv7 text from the injected clock.
    pub(crate) fn mint(&self) -> String {
        self.ids.mint_text(self.clock.utc_now().timestamp_millis())
    }

    pub(crate) fn mint_stage_id(&self) -> Option<StageId> {
        self.mint().parse().ok()
    }

    pub(crate) fn step(&self, step: CommandStep) {
        self.steps.reached(step);
    }

    pub(crate) fn switch_execution(&self, session: &SessionLogKey) -> Arc<tokio::sync::Mutex<()>> {
        self.owners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(session.clone())
            .or_default()
            .switches
            .clone()
    }
    /// The one owner of `session`: commands for it are decided one at a time.
    pub(crate) fn owner(&self, session: &SessionLogKey) -> Arc<tokio::sync::Mutex<OwnerState>> {
        self.owners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(session.clone())
            .or_default()
            .commands
            .clone()
    }

    pub(crate) fn waiting_updates(
        &self,
        key: &SessionLogKey,
    ) -> tokio::sync::watch::Sender<Option<switchboard_session_read_service::PassingWait>> {
        self.owners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(key.clone())
            .or_default()
            .wait
            .clone()
    }

    pub(crate) fn report_wait(
        &self,
        key: &SessionLogKey,
        reason: Option<switchboard_session_payloads::WaitingReason>,
    ) {
        if reason != Some(switchboard_session_payloads::WaitingReason::TextUnreadable) {
            self.writer.cancel_text_retry(key, None);
        }
        let next = reason.map(|reason| switchboard_session_read_service::PassingWait { reason });
        self.waiting_updates(key).send_if_modified(|current| {
            if *current == next {
                return false;
            }
            *current = next;
            true
        });
    }

    /// Every session's owner made so far, for a sweep across all of them.
    pub(crate) fn every_owner(&self) -> Vec<(SessionLogKey, Arc<tokio::sync::Mutex<OwnerState>>)> {
        self.owners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(session, owner)| (session.clone(), Arc::clone(&owner.commands)))
            .collect()
    }

    /// Admission check 1 (R70): version, machine, readiness, the session, and the caller's
    /// permissions over its workspace; only then the attachment generation. Every failure
    /// before the caller is authorized is the one refusal, and nothing is written.
    pub(crate) async fn admit(
        &self,
        principal: &VerifiedReadPrincipal,
        address: &SessionReadAddress,
        version: ReadContractVersion,
        needed: &[WorkspaceSessionPermission],
    ) -> Result<Admitted, NotAdmitted> {
        self.admit_leased(principal, address, version, needed, None, false)
            .await
    }

    pub(crate) async fn admit_leased(
        &self,
        principal: &VerifiedReadPrincipal,
        address: &SessionReadAddress,
        version: ReadContractVersion,
        needed: &[WorkspaceSessionPermission],
        lease: Option<&workspace_ids::SideLeaseId>,
        normal_only: bool,
    ) -> Result<Admitted, NotAdmitted> {
        if !version.is_served() || address.machine_id != self.machine_id {
            return Err(NotAdmitted::Refused);
        }
        if !self.writer.readiness().is_ready() {
            return Err(NotAdmitted::Unavailable(UnavailableReason::Recovering));
        }
        let (entry, history_only) = match self.directory.locate(&address.session_id).await {
            Some(entry) => (entry, false),
            None => (
                self.directory
                    .history(&address.session_id)
                    .await
                    .ok_or(NotAdmitted::Refused)?,
                true,
            ),
        };
        let (private, _) = self
            .directory
            .side_access(
                &entry,
                principal.person_id(),
                lease,
                self.clock.clone(),
                false,
            )
            .await
            .ok_or(NotAdmitted::Refused)?;
        if private && normal_only {
            return Err(NotAdmitted::Refused);
        }
        let head = match self.writer.head(&entry.log_key).await {
            Ok(Some(head)) => head,
            Ok(None) => return Err(NotAdmitted::Refused),
            Err(_) => {
                return Err(NotAdmitted::Unavailable(
                    UnavailableReason::StoreUnavailable,
                ));
            }
        };
        // A live log can have been bound since its directory entry was created.
        // History alone requires a matching, nonempty archived workspace.
        if (history_only && entry.workspace_id.is_none())
            || ((history_only || private) && entry.workspace_id != head.workspace_id)
        {
            return Err(NotAdmitted::Refused);
        }
        let fence =
            authorize_session_for(principal, head.workspace_id.as_ref(), &self.gate, needed)
                .ok_or(NotAdmitted::Refused)?;
        if address.attachment_generation != entry.attachment_generation {
            return Err(NotAdmitted::Refused);
        }
        Ok(Admitted {
            generation: entry.attachment_generation,
            log_key: entry.log_key,
            head,
            fence,
            person: principal.person_id().clone(),
        })
    }

    /// Check 2 (R70): whether a command admitted under `fence` may take effect now.
    pub(crate) fn effect_allowed(&self, fence: &ReleaseFence) -> EffectCheck {
        if self.gate.holds(fence) {
            EffectCheck::Allowed
        } else if fence.ticket.is_some() && !self.gate.authority_is_ready() {
            EffectCheck::AuthorityUnavailable
        } else {
            EffectCheck::Withdrawn
        }
    }

    /// Forces `payloads`, caused by `request_id`, in one group; the saved numbers or why not.
    pub(crate) async fn save(
        &self,
        session: &SessionLogKey,
        request_id: &str,
        payloads: Vec<SessionLogEventPayload>,
    ) -> Result<Vec<u64>, SessionLogCommitFailure> {
        let events: Vec<NewSessionLogEvent> = payloads
            .into_iter()
            .map(|payload| self.writer.new_command_event(request_id, payload))
            .collect();
        let committed = self
            .writer
            .commit_events(session.clone(), None, events)
            .await?;
        Ok(committed
            .events
            .iter()
            .map(|event| event.event_number)
            .collect())
    }
}

/// The result of check 2.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EffectCheck {
    Allowed,
    /// Central could not be asked: a queued prompt pauses, nothing is sent.
    AuthorityUnavailable,
    /// The sender may no longer drive the session: refused, nothing is sent.
    Withdrawn,
}
