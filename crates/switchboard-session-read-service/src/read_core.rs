//! What every read call shares, and the one order a session-targeted call is admitted in.
//!
//! A call naming an unserved contract version, another machine, a session this Router does
//! not hold, or a session the caller may not read gets the same refusal, so none of them says
//! whether the session exists. Authorization reads only the session's workspace binding; the
//! attachment generation, pins and positions are looked at only after it passes. Before the
//! session is looked up, the call can end only with the machine-wide endings.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use router_clock::RuntimeClock;
use switchboard_session_calls::{
    AuthorizedSessionEnding, MachineReadEnding, ReadContractVersion, SessionCallResponse,
    SessionReadEnding, StartAgainReason, UnavailableReason,
};
use switchboard_session_events::{RecoveryReadinessGate, SessionLogReadError, SessionLogWriter};
use switchboard_session_log::{SessionLogHead, SessionLogIdMint};
use switchboard_session_ports::VerifiedReadPrincipal;
use workspace_ids::{HistoryId, MachineId, RouterRunId, SessionReadAddress};

use crate::captured_position::CapturedPosition;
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
    pub(crate) waits: Option<Arc<dyn crate::WaitingReasonPort>>,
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

/// A session-targeted call that ended without a body.
pub(crate) enum Ended {
    /// Refused alike for every reason; says nothing about the session.
    Refused,
    /// Ended before the session was looked up.
    BeforeLookup(UnavailableReason),
    /// Ended after the caller was authorized. The ending tells about the session, so it is
    /// released only while the authority it was admitted under still holds.
    Authorized(Box<AuthorizedEnd>),
}

/// An ending after authorization, with the authority it is released under.
pub(crate) struct AuthorizedEnd {
    pub(crate) ending: AuthorizedSessionEnding,
    pub(crate) fence: ReleaseFence,
}

impl Ended {
    pub(crate) fn authorized(ending: AuthorizedSessionEnding, fence: ReleaseFence) -> Self {
        Self::Authorized(Box::new(AuthorizedEnd { ending, fence }))
    }
}

/// The one refusal: the same bytes for every reason.
pub(crate) fn refused<Body>() -> SessionCallResponse<Body> {
    SessionCallResponse::Ending {
        ending: SessionReadEnding::Refused,
    }
}

/// An addressed ending as a reply, before it is released.
pub(crate) fn authorized_ending<Body>(
    ending: AuthorizedSessionEnding,
) -> SessionCallResponse<Body> {
    SessionCallResponse::Ending {
        ending: SessionReadEnding::Authorized { ending },
    }
}

/// The authority a call was admitted under, once its caller is authorized; a call that ends
/// later releases its ending under it.
pub(crate) type AdmittedAuthority = OnceLock<ReleaseFence>;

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
            waits: None,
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
    /// authority over its workspace, and only then its attachment generation. The authority
    /// is recorded in `admitted_under` as soon as the caller is authorized.
    pub(crate) async fn admit(
        &self,
        principal: &VerifiedReadPrincipal,
        address: &SessionReadAddress,
        version: ReadContractVersion,
        lease: Option<&workspace_ids::SideLeaseId>,
        admitted_under: &AdmittedAuthority,
    ) -> Result<AdmittedSession, Ended> {
        if !version.is_served() || address.machine_id != self.machine_id {
            return Err(Ended::Refused);
        }
        if !self.readiness.is_ready() {
            return Err(Ended::BeforeLookup(UnavailableReason::Recovering));
        }
        let entry = self
            .directory
            .history(&address.session_id)
            .await
            .ok_or(Ended::Refused)?;
        self.directory
            .side_access(
                &entry,
                principal.person_id(),
                lease,
                self.clock.clone(),
                false,
            )
            .await
            .ok_or(Ended::Refused)?;
        // A matching saved workspace never waits for the writer. A missing or mismatched
        // head may precede the first binding, so decide from one fresh writer read then.
        let head = match self
            .writer
            .head_after_first_save(&entry.log_key, |head| {
                head.workspace_id == entry.workspace_id
            })
            .await
        {
            Ok(Some(head)) => head,
            Ok(None) => return Err(Ended::Refused),
            Err(error) => return Err(Ended::BeforeLookup(unavailable_reason(error))),
        };
        if entry.workspace_id != head.workspace_id {
            return Err(Ended::Refused);
        }
        let mut fence = authorize_session(principal, head.workspace_id.as_ref(), &self.gate)
            .ok_or(Ended::Refused)?;
        fence.session = Some(Arc::new(crate::SessionRelease {
            directory: self.directory.clone(),
            writer: self.writer.clone(),
            id: address.session_id.clone(),
            entry: entry.clone(),
        }));
        let _first_admission = admitted_under.set(fence.clone());
        if address.attachment_generation != entry.attachment_generation {
            return Err(Ended::authorized(
                AuthorizedSessionEnding::StartAgain {
                    address: address.clone(),
                    reason: StartAgainReason::AttachmentChanged,
                },
                fence,
            ));
        }
        let Ok(wire_history) = head.history_id.as_str().parse() else {
            return Err(Ended::authorized(store_unavailable(address), fence));
        };
        Ok(AdmittedSession {
            entry,
            head,
            fence,
            wire_history,
        })
    }

    /// Admission establishes authority, but its head may already be stale.
    pub(crate) async fn capture_position(
        &self,
        admitted: &AdmittedSession,
        address: &SessionReadAddress,
    ) -> Result<CapturedPosition, Ended> {
        #[cfg(feature = "test-support")]
        drop(self.gate.capture_hold().pass().await);
        let capture = self
            .writer
            .capture_position(&admitted.entry.log_key)
            .await
            .map_err(|_| Ended::authorized(store_unavailable(address), admitted.fence.clone()))?
            .ok_or(Ended::Refused)?;
        if capture.history_id != admitted.head.history_id {
            return Err(Ended::authorized(
                AuthorizedSessionEnding::StartAgain {
                    address: address.clone(),
                    reason: StartAgainReason::HistoryReplaced,
                },
                admitted.fence.clone(),
            ));
        }
        CapturedPosition::try_from(capture).map_err(|error| {
            Ended::authorized(
                failed_store_read(address, error.into()),
                admitted.fence.clone(),
            )
        })
    }

    /// A call's ending as its reply. An ending after authorization is released through the
    /// gate like any reply: once the authority it was admitted under advanced, it is the one
    /// refusal instead.
    pub(crate) async fn ending_reply<Body>(&self, ended: Ended) -> SessionCallResponse<Body> {
        match ended {
            Ended::Refused => refused(),
            Ended::BeforeLookup(reason) => SessionCallResponse::PreTargetEnding {
                ending: MachineReadEnding::Unavailable {
                    machine_id: self.machine_id.clone(),
                    reason,
                },
            },
            Ended::Authorized(end) => {
                let AuthorizedEnd { ending, fence } = *end;
                self.gate
                    .release(&fence, authorized_ending(ending))
                    .await
                    .unwrap_or_else(|_| refused())
            }
        }
    }

    /// Runs one unary call under the call deadline. A call that runs out of time ends
    /// cancelled or timed out: addressed once the caller was authorized, and then only while
    /// that authority still holds; machine-wide before.
    pub(crate) async fn within_deadline<Body>(
        &self,
        address: &SessionReadAddress,
        call: impl Future<Output = SessionCallResponse<Body>>,
        admitted_under: &AdmittedAuthority,
    ) -> SessionCallResponse<Body> {
        match router_clock::timeout(self.clock.as_ref(), self.limits.call_deadline, call).await {
            Ok(response) => response,
            Err(router_clock::WaitElapsed) => match admitted_under.get() {
                // Decided at the deadline and handed over at once: no test holds it.
                Some(fence) => self
                    .gate
                    .release_unheld(
                        fence,
                        authorized_ending(AuthorizedSessionEnding::CancelledOrTimedOut {
                            address: address.clone(),
                        }),
                    )
                    .await
                    .unwrap_or_else(|_| refused()),
                None => SessionCallResponse::PreTargetEnding {
                    ending: MachineReadEnding::CancelledOrTimedOut {
                        machine_id: self.machine_id.clone(),
                    },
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

pub(crate) fn failed_store_read(
    address: &SessionReadAddress,
    error: SessionLogReadError,
) -> AuthorizedSessionEnding {
    // Log the classified failure only. A decoder's source can contain stored content.
    tracing::warn!(?address, reason = %error, "session log read failed");
    store_unavailable(address)
}

fn store_unavailable(address: &SessionReadAddress) -> AuthorizedSessionEnding {
    AuthorizedSessionEnding::Unavailable {
        address: address.clone(),
        reason: UnavailableReason::StoreUnavailable,
    }
}
