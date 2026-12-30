//! One reader connection's five read calls. Each is admitted in the service's one order and
//! every reply is released through the revocation gate. None starts or loads a session.

use std::sync::Arc;

use switchboard_session_calls::{
    AuthorizedSessionEnding, FollowRequest, FollowStart, InspectBody, InspectRequest,
    InspectResponse, PageRequest, PageResponse, PageSelector, ReadContractVersion,
    SessionCallResponse, SessionPosition, SessionReadiness, SessionTargetError, StartAgainReason,
    UnavailableReason,
};
use switchboard_session_log::{SessionLogHistoryId, SessionLogKey};
use switchboard_session_ports::{VerifiedReadPrincipal, WorkspaceSessionPermission};
use workspace_ids::{HistoryId, PinId, SessionReadAddress};

#[path = "read_connection_queries.rs"]
mod read_connection_queries;
use crate::captured_position::CapturedPosition;
use crate::follow_queue::StreamEnding;
use crate::follow_stream::{AdmittedFollow, FollowFrom, FollowRelease, ReadFollow, ReceiptDetail};
use crate::page_reader::{PageCut, PageOutcome, PageSlice};
use crate::pin_table::{ConnectionId, PinLookup, PinReservation, PinnedCut};
use crate::read_authorization::authorize_session_for;
use crate::read_core::{
    AdmittedAuthority, AdmittedSession, AuthorizedEnd, Ended, ReadCore, authorized_ending,
    failed_store_read, refused, unavailable_reason,
};

/// One reader connection. Its pins are released when it drops.
pub struct ReadConnection {
    core: Arc<ReadCore>,
    id: ConnectionId,
}

impl Drop for ReadConnection {
    fn drop(&mut self) {
        self.core.pins.release_connection(self.id);
    }
}

/// A fresh page's pin stays with the reader only when the page itself was answered.
fn keep_pin_if_answered<Body>(
    reservation: Option<PinReservation<'_>>,
    response: &SessionCallResponse<Body>,
) {
    if let Some(reservation) = reservation
        && matches!(response, SessionCallResponse::Ok { .. })
    {
        reservation.delivered();
    }
}

fn ok<Body>(
    address: &SessionReadAddress,
    position: &CapturedPosition,
    body: Body,
) -> SessionCallResponse<Body> {
    SessionCallResponse::Ok {
        address: address.clone(),
        waiting_prompts: position.waiting.to_vec(),
        unreadable_waiting: position.unreadable_waiting,
        body,
    }
}

/// The position used by a continuation or a waiting-approvals read.
struct FoundPin {
    pin_id: PinId,
    position: CapturedPosition,
}

impl ReadConnection {
    pub(crate) fn new(core: Arc<ReadCore>, id: ConnectionId) -> Self {
        Self { core, id }
    }

    /// The machine this Router reads for: what a machine-wide ending names.
    #[must_use]
    pub fn machine_id(&self) -> &workspace_ids::MachineId {
        &self.core.machine_id
    }

    /// A fresh UUIDv7 from the injected clock's time.
    fn mint<Id: std::str::FromStr>(&self) -> Option<Id> {
        self.core
            .ids
            .mint_text(self.core.clock.utc_now().timestamp_millis())
            .parse()
            .ok()
    }

    /// A fresh page's pin, given back unless the page is delivered.
    fn reserve_pin(
        &self,
        principal: &VerifiedReadPrincipal,
        address: &SessionReadAddress,
        admitted: &AdmittedSession,
        pin_id: PinId,
        position: &CapturedPosition,
    ) -> Option<PinReservation<'_>> {
        let now = self.core.now();
        self.core
            .pins
            .reserve(
                pin_id,
                PinnedCut {
                    connection: self.id,
                    person_id: principal.person_id().clone(),
                    address: address.clone(),
                    log_key: admitted.entry.log_key.clone(),
                    position: position.clone(),
                    fence: admitted.fence.clone(),
                    expires_at: now.after(self.core.limits.pin_lifetime),
                },
                now,
                &self.core.limits,
            )
            .ok()
    }

    /// The pin a continuation names, checked against the session's current history.
    ///
    /// The caller is already admitted for this session, so a pin this connection no longer
    /// holds (expired, collected after expiry, taken in an earlier Router run, or never this
    /// connection's) is answered "start again" (R52): pins are memory-only, and one that is gone
    /// reads as expired. A pin whose authority was revoked is refused like any revoked read.
    fn continue_pin(
        &self,
        principal: &VerifiedReadPrincipal,
        address: &SessionReadAddress,
        admitted: &AdmittedSession,
        pin_id: &PinId,
    ) -> Result<FoundPin, Ended> {
        match self.core.pins.find(
            pin_id,
            self.id,
            principal.person_id(),
            address,
            self.core.now(),
        ) {
            PinLookup::Missing | PinLookup::Expired => Err(Ended::authorized(
                AuthorizedSessionEnding::StartAgain {
                    address: address.clone(),
                    reason: StartAgainReason::PinExpired,
                },
                admitted.fence.clone(),
            )),
            PinLookup::Found(cut) if !self.core.gate.holds(&cut.fence) => Err(Ended::Refused),
            PinLookup::Found(cut) if cut.position.history_id != admitted.head.history_id => {
                Err(Ended::authorized(
                    AuthorizedSessionEnding::StartAgain {
                        address: address.clone(),
                        reason: StartAgainReason::HistoryReplaced,
                    },
                    admitted.fence.clone(),
                ))
            }
            PinLookup::Found(cut) => Ok(FoundPin {
                pin_id: pin_id.clone(),
                position: cut.position,
            }),
        }
    }

    fn receipt_detail(
        &self,
        principal: &VerifiedReadPrincipal,
        admitted: &AdmittedSession,
        version: ReadContractVersion,
    ) -> ReceiptDetail {
        if authorize_session_for(
            principal,
            admitted.head.workspace_id.as_ref(),
            &self.core.gate,
            &[WorkspaceSessionPermission::DriveSessions],
        )
        .is_some()
        {
            ReceiptDetail::Status(version)
        } else {
            ReceiptDetail::StepOnly(version)
        }
    }

    fn visible_position(
        &self,
        principal: &VerifiedReadPrincipal,
        admitted: &AdmittedSession,
        version: ReadContractVersion,
        position: CapturedPosition,
    ) -> CapturedPosition {
        let detail = self.receipt_detail(principal, admitted, version);
        let wait = self
            .core
            .waits
            .as_ref()
            .filter(|_| detail.shows_reasons())
            .and_then(|port| port.subscribe(&admitted.entry.log_key).borrow().clone());
        detail.project(position, wait.as_ref())
    }

    async fn inspect_now(
        &self,
        principal: &VerifiedReadPrincipal,
        request: InspectRequest,
        admitted_under: &AdmittedAuthority,
    ) -> InspectResponse {
        let address = &request.address;
        let admitted = match self
            .core
            .admit(
                principal,
                address,
                request.read_version,
                request.side_lease_id.as_ref(),
                admitted_under,
            )
            .await
        {
            Ok(admitted) => admitted,
            Err(ended) => return self.core.ending_reply(ended).await,
        };
        let position = match self.core.capture_position(&admitted, address).await {
            Ok(position) => position,
            Err(ended) => return self.core.ending_reply(ended).await,
        };
        let saved_head = position.cut.event_number.into();
        let history_id = admitted.wire_history.clone();
        let readiness = if admitted.entry.running {
            SessionReadiness::Live {
                history_id,
                saved_head,
                router_run_id: self.core.router_run_id.clone(),
            }
        } else {
            SessionReadiness::SavedNotLoaded {
                history_id,
                saved_head,
            }
        };
        self.release(
            &admitted,
            ok(
                address,
                &self.visible_position(principal, &admitted, request.read_version, position),
                InspectBody { readiness },
            ),
        )
        .await
    }

    async fn page_now(
        &self,
        principal: &VerifiedReadPrincipal,
        request: PageRequest,
        admitted_under: &AdmittedAuthority,
    ) -> PageResponse {
        let address = &request.address;
        let admitted = match self
            .core
            .admit(
                principal,
                address,
                request.read_version,
                request.side_lease_id.as_ref(),
                admitted_under,
            )
            .await
        {
            Ok(admitted) => admitted,
            Err(ended) => return self.core.ending_reply(ended).await,
        };
        // A fresh page's pin counts against the caps while the page is read, and is given back
        // unless the page is delivered.
        let mut reservation = None;
        let (mut found, slice) = match &request.selector {
            PageSelector::Newest => {
                let position = match self.core.capture_position(&admitted, address).await {
                    Ok(position) => position,
                    Err(ended) => return self.core.ending_reply(ended).await,
                };
                let Some(reserved) = self.mint().and_then(|pin_id| {
                    self.reserve_pin(principal, address, &admitted, pin_id, &position)
                }) else {
                    return refused();
                };
                let found = FoundPin {
                    pin_id: reserved.pin_id().clone(),
                    position,
                };
                reservation = Some(reserved);
                (found, PageSlice::Newest)
            }
            PageSelector::OlderThan { pin_id, before } => {
                match self.continue_pin(principal, address, &admitted, pin_id) {
                    Ok(found) => (found, PageSlice::OlderThan(*before)),
                    Err(ended) => return self.core.ending_reply(ended).await,
                }
            }
            PageSelector::NewerThan { pin_id, after } => {
                match self.continue_pin(principal, address, &admitted, pin_id) {
                    Ok(found) => (found, PageSlice::NewerThan(*after)),
                    Err(ended) => return self.core.ending_reply(ended).await,
                }
            }
            PageSelector::Around { target } => {
                return self
                    .page_around(principal, &request, &admitted, target)
                    .await;
            }
        };
        found.position =
            self.visible_position(principal, &admitted, request.read_version, found.position);
        let outcome = self
            .page_cut(&request, &admitted, &found.pin_id, &found.position)
            .read(&self.core.writer, slice)
            .await;
        let response = match outcome {
            Ok(PageOutcome::Page(body)) => ok(address, &found.position, body),
            Ok(PageOutcome::TooLarge { needed_bytes }) => SessionCallResponse::TargetError {
                address: address.clone(),
                error: SessionTargetError::ItemTooLarge { needed_bytes },
            },
            Err(error) => authorized_ending(failed_store_read(address, error)),
        };
        let response = self.release(&admitted, response).await;
        keep_pin_if_answered(reservation, &response);
        response
    }

    fn page_cut<'cut>(
        &self,
        request: &'cut PageRequest,
        admitted: &'cut AdmittedSession,
        pin_id: &'cut PinId,
        position: &'cut CapturedPosition,
    ) -> PageCut<'cut> {
        PageCut {
            include_open_turn: request.read_version == ReadContractVersion::V2
                && matches!(request.selector, PageSelector::Newest),
            address: &request.address,
            pin_id,
            position,
            wire_history: &admitted.wire_history,
            limit: request.limit.min(self.core.limits.page_item_cap),
            max_bytes: request.max_bytes.min(self.core.limits.page_byte_cap),
        }
    }

    async fn page_around(
        &self,
        principal: &VerifiedReadPrincipal,
        request: &PageRequest,
        admitted: &AdmittedSession,
        target: &switchboard_session_calls::SearchHitRef,
    ) -> PageResponse {
        let address = &request.address;
        let hit_expired = || SessionCallResponse::TargetError {
            address: address.clone(),
            error: SessionTargetError::HitExpired,
        };
        if target.history_id != admitted.wire_history {
            return self.release(admitted, hit_expired()).await;
        }
        let Some(pin_id) = self.mint::<PinId>() else {
            return refused();
        };
        let position = match self.core.capture_position(admitted, address).await {
            Ok(position) => position,
            Err(ended) => return self.core.ending_reply(ended).await,
        };
        let visible =
            self.visible_position(principal, admitted, request.read_version, position.clone());
        let outcome = self
            .page_cut(request, admitted, &pin_id, &visible)
            .around(&self.core.writer, target)
            .await;
        let (response, reservation) = match outcome {
            Ok(None) => (hit_expired(), None),
            Ok(Some(PageOutcome::TooLarge { needed_bytes })) => (
                SessionCallResponse::TargetError {
                    address: address.clone(),
                    error: SessionTargetError::ItemTooLarge { needed_bytes },
                },
                None,
            ),
            // The fresh pin is taken only for a page, and kept only once it is delivered.
            Ok(Some(PageOutcome::Page(body))) => {
                let Some(reserved) =
                    self.reserve_pin(principal, address, admitted, pin_id, &position)
                else {
                    return refused();
                };
                (ok(address, &visible, body), Some(reserved))
            }
            Err(error) => (authorized_ending(failed_store_read(address, error)), None),
        };
        let response = self.release(admitted, response).await;
        keep_pin_if_answered(reservation, &response);
        response
    }

    async fn release<Body>(
        &self,
        admitted: &AdmittedSession,
        response: SessionCallResponse<Body>,
    ) -> SessionCallResponse<Body> {
        self.core
            .gate
            .release(&admitted.fence, response)
            .await
            .unwrap_or_else(|_| refused())
    }
}

#[path = "sessions/read_connection_follow.rs"]
mod follow;

#[path = "read_connection_ports.rs"]
mod ports;

#[path = "read_connection_load.rs"]
mod load;
pub use load::{AdmittedLoad, LoadAdmission};
