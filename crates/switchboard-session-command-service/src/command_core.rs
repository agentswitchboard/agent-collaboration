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
use crate::command_ports::{
    AgentLiveState, CentralSessionCommandPort, CommandAgentPort, TurnEnding,
};
use crate::command_steps::{CommandStep, CommandStepProbe};
use crate::command_values::Stage;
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
    /// How often unmatched titles are published again (R75).
    pub title_retry_interval: Duration,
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
            title_retry_interval: Duration::from_secs(5),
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

/// Explicit releases accepted while a stop is settling. Each named release
/// keeps the command that caused it for the atomic pause and release.
#[derive(Clone, Default)]
pub(crate) enum AfterStop {
    #[default]
    Pause,
    Resume,
    Named(BTreeMap<String, String>),
}

impl AfterStop {
    /// A release saved before the stop's queue-wide pause must survive that pause.
    pub(crate) fn remember_release(&mut self, target: &str, request: &str) {
        if matches!(self, Self::Pause) {
            *self = Self::Named(BTreeMap::new());
        }
        if let Self::Named(releases) = self {
            releases.insert(target.to_owned(), request.to_owned());
        }
    }
}

/// One session's in-memory command state, held under its owner's lock. Nothing here is a
/// second record: it is lost on restart, and the log alone decides every answer after one.
#[derive(Default)]
pub(crate) struct OwnerState {
    /// Only a provider-record failure needs the directory commit wake.
    pub(crate) awaiting_record: bool,
    /// A refused handover cannot be tried again while its atomic hand-back is unsaved.
    pub(crate) pending_hold: Option<(
        workspace_ids::RequestId,
        Vec<switchboard_session_log::SessionLogEventPayload>,
    )>,
    /// R68: the turn a stop was sent for; no next turn starts until it settles.
    pub(crate) stop_fence: Option<TurnId>,
    pub(crate) after_stop: AfterStop,
    /// The last turn whose end was settled. A missed end is settled early, and its event
    /// can still arrive: it must not pause what someone has resumed since.
    pub(crate) settled_turn: Option<TurnId>,
    /// Followers of this direct start do not inherit the previous turn's stop.
    pub(crate) started_after_stop: Option<TurnId>,
    /// A settled stop or unavailable authority parks the queue even if the log is down.
    pub(crate) pause_owed: Option<switchboard_session_log::QueuePauseReason>,
    /// D46: stops sent once while the disk could not write, by request id.
    pub(crate) unrecorded_stops: BTreeMap<String, UnrecordedStop>,
    /// Prompts being sent in pieces, by stage id.
    pub(crate) stages: BTreeMap<String, Stage>,
    /// A release renews only the sender's entries, and only until restart.
    pub(crate) renewals: BTreeMap<String, switchboard_session_log::QueuedAuthority>,
    /// A restart begins with a paused queue and no observation yet.
    pub(crate) closures_seen: Option<u64>,
    pub(crate) authority_wait: Option<AuthorityWait>,
}

impl OwnerState {
    /// The person's saved release wins over the last end already visible at
    /// that point. A turn still stopping keeps its existing settlement rules.
    pub(crate) fn accept_release(&mut self, live: Option<&AgentLiveState>) {
        self.authority_wait = None;
        self.pause_owed = None;
        let Some(live) = live else { return };
        if live.running_turn().is_none() {
            if let Some((turn, _)) = &live.last_ended {
                self.settled_turn = Some(turn.clone());
                if self.stop_fence.as_ref() == Some(turn) {
                    self.stop_fence = None;
                }
            }
        } else if self.stop_fence.is_none() {
            self.stop_fence = live.stopping_turn().cloned();
        }
    }

    /// Both a hub event and a snapshot can settle a stop. Only the first
    /// observation may park the queue or consume a remembered release.
    pub(crate) fn settle_end(&mut self, turn: &TurnId, ending: TurnEnding) {
        if self.settled_turn.as_ref() == Some(turn) {
            return;
        }
        self.started_after_stop = None;
        self.settled_turn = Some(turn.clone());
        if self.stop_fence.as_ref() == Some(turn) {
            self.stop_fence = None;
            if matches!(self.after_stop, AfterStop::Resume) {
                self.after_stop = AfterStop::Pause;
                return;
            }
        } else if ending != TurnEnding::Cancelled {
            return;
        }
        self.authority_wait = None;
        self.pause_owed = Some(switchboard_session_log::QueuePauseReason::UserInterrupt);
    }
}

/// Only entries runnable before this outage may be released on reconnect.
pub(crate) struct AuthorityWait {
    pub(crate) ready_count: u64,
    pub(crate) entries: Vec<workspace_ids::RequestId>,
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
    commands: Arc<tokio::sync::Mutex<OwnerState>>,
    wait: tokio::sync::watch::Sender<Option<switchboard_session_read_service::PassingWait>>,
}

impl Default for SessionOwner {
    fn default() -> Self {
        Self {
            commands: Arc::default(),
            wait: tokio::sync::watch::channel(None).0,
        }
    }
}

pub(crate) struct CommandCore {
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
        state: &OwnerState,
        reason: Option<switchboard_session_payloads::WaitingReason>,
    ) {
        let next = reason.map(|reason| switchboard_session_read_service::PassingWait {
            reason,
            parked: state
                .authority_wait
                .as_ref()
                .map(|wait| wait.entries.clone())
                .unwrap_or_default(),
        });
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
        if history_only && (entry.workspace_id.is_none() || entry.workspace_id != head.workspace_id)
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
