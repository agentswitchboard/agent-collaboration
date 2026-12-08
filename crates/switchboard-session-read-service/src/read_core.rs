//! What every read call shares, and the one order a session-targeted call is admitted in.
//!
//! A call naming an unserved contract version, another machine, a session this Router does
//! not hold, or a session the caller may not read gets the same refusal, so none of them says
//! whether the session exists. Authorization reads only the session's workspace binding; the
//! attachment generation, pins and positions are looked at only after it passes. Before the
//! session is looked up, the call can end only with the machine-wide endings.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use router_clock::RuntimeClock;
use switchboard_session_calls::{
    AuthorizedSessionEnding, MachineReadEnding, ReadContractVersion, SessionCallResponse,
    SessionReadEnding, StartAgainReason, UnavailableReason,
};
use switchboard_session_events::{RecoveryReadinessGate, SessionLogReadError, SessionLogWriter};
use switchboard_session_log::{SessionLogHead, SessionLogIdMint};
use switchboard_session_ports::VerifiedReadPrincipal;
use workspace_ids::{HistoryId, MachineId, RouterRunId, SessionReadAddress};

use crate::pin_table::{ConnectionId, PinTable};
use crate::read_authorization::authorize_session;
use crate::read_limits::ReadLimits;
use crate::read_service_ports::{
    ApprovalWaitDisclosure, ReadSessionDirectory, SessionDirectoryEntry,
};
use crate::revocation_gate::{ReleaseFence, RevocationGate};
use crate::search_reader::SearchResults;

/// What the composition root gives the read service.
pub struct ReadServiceParts {
    pub writer: Arc<SessionLogWriter>,
    pub directory: Arc<dyn ReadSessionDirectory>,
    pub disclosure: Arc<dyn ApprovalWaitDisclosure>,
    pub gate: Arc<RevocationGate>,
    pub clock: Arc<dyn RuntimeClock>,
    pub machine_id: MachineId,
    pub router_run_id: RouterRunId,
    pub limits: ReadLimits,
}

pub(crate) struct ReadCore {
    pub(crate) writer: Arc<SessionLogWriter>,
    pub(crate) readiness: RecoveryReadinessGate,
    pub(crate) directory: Arc<dyn ReadSessionDirectory>,
    pub(crate) disclosure: Arc<dyn ApprovalWaitDisclosure>,
    pub(crate) gate: Arc<RevocationGate>,
    pub(crate) clock: Arc<dyn RuntimeClock>,
    pub(crate) machine_id: MachineId,
    pub(crate) router_run_id: RouterRunId,
    pub(crate) limits: ReadLimits,
    pub(crate) pins: PinTable,
    pub(crate) searches: SearchResults,
    pub(crate) ids: SessionLogIdMint,
    next_connection: AtomicU64,
}

/// The read contract versions this Router serves.
pub(crate) fn serves(version: ReadContractVersion) -> bool {
    version == ReadContractVersion::FIRST
}

/// A session-targeted call that ended without a body.
pub(crate) enum Ended {
    /// Refused alike for every reason; says nothing about the session.
    Refused,
    /// Ended before the session was looked up.
    BeforeLookup(UnavailableReason),
    Authorized(AuthorizedSessionEnding),
}

impl Ended {
    pub(crate) fn into_response<Body>(self, machine_id: &MachineId) -> SessionCallResponse<Body> {
        match self {
            Self::Refused => SessionCallResponse::Ending {
                ending: SessionReadEnding::Refused,
            },
            Self::BeforeLookup(reason) => SessionCallResponse::PreTargetEnding {
                ending: MachineReadEnding::Unavailable {
                    machine_id: machine_id.clone(),
                    reason,
                },
            },
            Self::Authorized(ending) => SessionCallResponse::Ending {
                ending: SessionReadEnding::Authorized { ending },
            },
        }
    }
}

/// A session a caller may read, admitted in the one order.
pub(crate) struct AdmittedSession {
    pub(crate) entry: SessionDirectoryEntry,
    pub(crate) head: SessionLogHead,
    pub(crate) fence: ReleaseFence,
    pub(crate) wire_history: HistoryId,
}

impl ReadCore {
    pub(crate) fn new(parts: ReadServiceParts) -> Self {
        Self {
            readiness: parts.writer.readiness(),
            writer: parts.writer,
            directory: parts.directory,
            disclosure: parts.disclosure,
            gate: parts.gate,
            clock: parts.clock,
            machine_id: parts.machine_id,
            router_run_id: parts.router_run_id,
            limits: parts.limits,
            pins: PinTable::default(),
            searches: SearchResults::default(),
            ids: SessionLogIdMint::new(),
            next_connection: AtomicU64::new(1),
        }
    }

    pub(crate) fn next_connection_id(&self) -> ConnectionId {
        ConnectionId(self.next_connection.fetch_add(1, Ordering::Relaxed))
    }

    pub(crate) fn now(&self) -> router_clock::ClockInstant {
        self.clock.monotonic_now()
    }

    /// Admits a session-targeted call: version, machine, readiness, the session, the caller's
    /// authority over its workspace, and only then its attachment generation.
    pub(crate) async fn admit(
        &self,
        principal: &VerifiedReadPrincipal,
        address: &SessionReadAddress,
        version: ReadContractVersion,
        authorized: &AtomicBool,
    ) -> Result<AdmittedSession, Ended> {
        if !serves(version) || address.machine_id != self.machine_id {
            return Err(Ended::Refused);
        }
        if !self.readiness.is_ready() {
            return Err(Ended::BeforeLookup(UnavailableReason::Recovering));
        }
        let entry = self
            .directory
            .locate(&address.session_id)
            .ok_or(Ended::Refused)?;
        let head = match self.writer.head(&entry.log_key).await {
            Ok(Some(head)) => head,
            Ok(None) => return Err(Ended::Refused),
            Err(error) => return Err(Ended::BeforeLookup(unavailable_reason(error))),
        };
        let fence = authorize_session(principal, head.workspace_id.as_ref(), &self.gate)
            .ok_or(Ended::Refused)?;
        authorized.store(true, Ordering::Release);
        if address.attachment_generation != entry.attachment_generation {
            return Err(Ended::Authorized(AuthorizedSessionEnding::StartAgain {
                address: address.clone(),
                reason: StartAgainReason::AttachmentChanged,
            }));
        }
        let wire_history = head
            .history_id
            .as_str()
            .parse()
            .map_err(|_| Ended::Authorized(store_unavailable(address)))?;
        Ok(AdmittedSession {
            entry,
            head,
            fence,
            wire_history,
        })
    }

    /// Runs one unary call under the call deadline. A call that runs out of time ends
    /// cancelled or timed out: addressed once the caller was authorized, machine-wide before.
    pub(crate) async fn within_deadline<Body>(
        &self,
        address: &SessionReadAddress,
        call: impl Future<Output = SessionCallResponse<Body>>,
        authorized: &AtomicBool,
    ) -> SessionCallResponse<Body> {
        match router_clock::timeout(self.clock.as_ref(), self.limits.call_deadline, call).await {
            Ok(response) => response,
            Err(router_clock::WaitElapsed) if authorized.load(Ordering::Acquire) => {
                SessionCallResponse::Ending {
                    ending: SessionReadEnding::Authorized {
                        ending: AuthorizedSessionEnding::CancelledOrTimedOut {
                            address: address.clone(),
                        },
                    },
                }
            }
            Err(router_clock::WaitElapsed) => SessionCallResponse::PreTargetEnding {
                ending: MachineReadEnding::CancelledOrTimedOut {
                    machine_id: self.machine_id.clone(),
                },
            },
        }
    }
}

pub(crate) fn unavailable_reason(error: SessionLogReadError) -> UnavailableReason {
    match error {
        SessionLogReadError::Recovering => UnavailableReason::Recovering,
        SessionLogReadError::Unavailable(_) => UnavailableReason::StoreUnavailable,
    }
}

pub(crate) fn store_unavailable(address: &SessionReadAddress) -> AuthorizedSessionEnding {
    AuthorizedSessionEnding::Unavailable {
        address: address.clone(),
        reason: UnavailableReason::StoreUnavailable,
    }
}
