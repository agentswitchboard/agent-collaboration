//! One reader connection's five read calls. Each is admitted in the service's one order and
//! every reply is released through the revocation gate. None starts or loads a session.

use std::sync::Arc;

use switchboard_session_calls::{
    AuthorizedSessionEnding, FollowRequest, FollowStart, InspectBody, InspectRequest,
    InspectResponse, MachineReadEnding, PageRequest, PageResponse, PageSelector, SearchRequest,
    SearchResponse, SearchSelector, SessionCallResponse, SessionPosition, SessionReadiness,
    SessionTargetError, StartAgainReason, UnavailableReason, WaitingApprovalsRequest,
    WaitingApprovalsResponse,
};
use switchboard_session_log::{SessionLogHistoryId, SessionLogKey};
use switchboard_session_ports::{SessionReadPort, VerifiedReadPrincipal};
use workspace_ids::{HistoryId, PinId, SessionReadAddress};

use crate::approval_history::WaitsCut;
use crate::follow_queue::StreamEnding;
use crate::follow_stream::{AdmittedFollow, FollowFrom, FollowRelease, ReadFollow};
use crate::page_reader::{PageCut, PageOutcome, PageSlice};
use crate::pin_table::{ConnectionId, PinLookup, PinReservation, PinnedCut};
use crate::read_authorization::authorize_search;
use crate::read_core::{
    AdmittedAuthority, AdmittedSession, AuthorizedEnd, Ended, ReadCore, authorized_ending, refused,
    serves, store_unavailable, unavailable_reason,
};
use crate::search_reader::wire_hits;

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

fn ok<Body>(address: &SessionReadAddress, body: Body) -> SessionCallResponse<Body> {
    SessionCallResponse::Ok {
        address: address.clone(),
        waiting_prompts: Vec::new(),
        body,
    }
}

/// The pinned cut a page or waits read reads.
struct FoundPin {
    pin_id: PinId,
    history_id: SessionLogHistoryId,
    as_of: u64,
}

impl ReadConnection {
    pub(crate) fn new(core: Arc<ReadCore>, id: ConnectionId) -> Self {
        Self { core, id }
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
                    history_id: admitted.head.history_id.clone(),
                    as_of: admitted.head.newest_event_number,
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
            PinLookup::Found(cut) if cut.history_id != admitted.head.history_id => {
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
                history_id: cut.history_id,
                as_of: cut.as_of,
            }),
        }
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
            .admit(principal, address, request.read_version, admitted_under)
            .await
        {
            Ok(admitted) => admitted,
            Err(ended) => return self.core.ending_reply(ended).await,
        };
        let saved_head = admitted.head.newest_event_number.into();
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
        self.release(&admitted, ok(address, InspectBody { readiness }))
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
            .admit(principal, address, request.read_version, admitted_under)
            .await
        {
            Ok(admitted) => admitted,
            Err(ended) => return self.core.ending_reply(ended).await,
        };
        // A fresh page's pin counts against the caps while the page is read, and is given back
        // unless the page is delivered.
        let mut reservation = None;
        let (found, slice) = match &request.selector {
            PageSelector::Newest => {
                let Some(reserved) = self
                    .mint()
                    .and_then(|pin_id| self.reserve_pin(principal, address, &admitted, pin_id))
                else {
                    return refused();
                };
                let found = FoundPin {
                    pin_id: reserved.pin_id().clone(),
                    history_id: admitted.head.history_id.clone(),
                    as_of: admitted.head.newest_event_number,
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
        let outcome = self
            .page_cut(
                &request,
                &admitted,
                &found.pin_id,
                &found.history_id,
                found.as_of,
            )
            .read(&self.core.writer, slice)
            .await;
        let response = match outcome {
            Ok(PageOutcome::Page(body)) => ok(address, body),
            Ok(PageOutcome::TooLarge { needed_bytes }) => SessionCallResponse::TargetError {
                address: address.clone(),
                error: SessionTargetError::ItemTooLarge { needed_bytes },
            },
            Err(_) => authorized_ending(store_unavailable(address)),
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
        history_id: &'cut SessionLogHistoryId,
        as_of: u64,
    ) -> PageCut<'cut> {
        PageCut {
            address: &request.address,
            pin_id,
            history_id,
            wire_history: &admitted.wire_history,
            as_of,
            limit: request.limit,
            max_bytes: request.max_bytes,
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
        let as_of = admitted.head.newest_event_number;
        let outcome = self
            .page_cut(request, admitted, &pin_id, &admitted.head.history_id, as_of)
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
                let Some(reserved) = self.reserve_pin(principal, address, admitted, pin_id) else {
                    return refused();
                };
                (ok(address, body), Some(reserved))
            }
            Err(_) => (authorized_ending(store_unavailable(address)), None),
        };
        let response = self.release(admitted, response).await;
        keep_pin_if_answered(reservation, &response);
        response
    }

    async fn waiting_now(
        &self,
        principal: &VerifiedReadPrincipal,
        request: WaitingApprovalsRequest,
        admitted_under: &AdmittedAuthority,
    ) -> WaitingApprovalsResponse {
        let address = &request.address;
        let admitted = match self
            .core
            .admit(principal, address, request.read_version, admitted_under)
            .await
        {
            Ok(admitted) => admitted,
            Err(ended) => return self.core.ending_reply(ended).await,
        };
        let found = match self.continue_pin(principal, address, &admitted, &request.pin_id) {
            Ok(found) => found,
            Err(ended) => return self.core.ending_reply(ended).await,
        };
        let cut = WaitsCut {
            pin_id: &found.pin_id,
            history_id: &found.history_id,
            wire_history: &admitted.wire_history,
            as_of: found.as_of,
            replay_batch: self.core.limits.replay_batch_events,
        };
        match cut
            .read(&self.core.writer, principal, self.core.disclosure.as_ref())
            .await
        {
            Ok(body) => self.release(&admitted, ok(address, body)).await,
            Err(_) => {
                self.release(&admitted, authorized_ending(store_unavailable(address)))
                    .await
            }
        }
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

    async fn search_now(
        &self,
        principal: &VerifiedReadPrincipal,
        request: SearchRequest,
    ) -> SearchResponse {
        let refused = SearchResponse::Ending {
            ending: MachineReadEnding::Refused,
        };
        if !serves(request.read_version) || request.machine_id != self.core.machine_id {
            return refused;
        }
        if !self.core.readiness.is_ready() {
            return self.search_unavailable(UnavailableReason::Recovering);
        }
        let Some(authority) = authorize_search(principal, &self.core.gate) else {
            return refused;
        };
        let now = self.core.now();
        let limits = &self.core.limits;
        let body = match request.selector {
            SearchSelector::Words { words } => {
                let fetch =
                    u32::try_from(limits.search_hit_cap.saturating_add(1)).unwrap_or(u32::MAX);
                let logged = match self
                    .core
                    .writer
                    .search(words.as_str(), &authority.scope, fetch)
                    .await
                {
                    Ok(logged) => logged,
                    Err(error) => return self.search_unavailable(unavailable_reason(error)),
                };
                let hits = wire_hits(logged, &self.core.machine_id, self.core.directory.as_ref());
                let Some(result_id) = self.mint::<workspace_ids::SearchResultId>() else {
                    return refused;
                };
                self.core.searches.keep(
                    result_id.clone(),
                    authority.digest.clone(),
                    hits,
                    now,
                    limits,
                );
                self.core.searches.page(
                    &result_id,
                    &authority.digest,
                    0,
                    request.limit.get(),
                    now,
                    limits,
                )
            }
            SearchSelector::Next {
                result_id,
                from_hit,
            } => self.core.searches.page(
                &result_id,
                &authority.digest,
                from_hit,
                request.limit.get(),
                now,
                limits,
            ),
        };
        let Ok(body) = body else {
            return refused;
        };
        self.core
            .gate
            .release(&authority.fence, SearchResponse::Ok { body })
            .await
            .unwrap_or(refused)
    }

    fn search_unavailable(&self, reason: UnavailableReason) -> SearchResponse {
        SearchResponse::Ending {
            ending: MachineReadEnding::Unavailable {
                machine_id: self.core.machine_id.clone(),
                reason,
            },
        }
    }

    async fn follow_now(
        &self,
        principal: &VerifiedReadPrincipal,
        request: FollowRequest,
    ) -> ReadFollow {
        let address = request.address.clone();
        let admitted_under = AdmittedAuthority::new();
        let admitted = match self
            .core
            .admit(principal, &address, request.read_version, &admitted_under)
            .await
        {
            Ok(admitted) => admitted,
            Err(ended) => {
                let (ending, release) = self.stream_ending(ended);
                return ReadFollow::ended(address, ending, release);
            }
        };
        // Every ending from here on tells about the session: it is released under the
        // authority the follow was admitted under.
        let ended = |ending| {
            ReadFollow::ended(address.clone(), ending, Some(self.release_under(&admitted)))
        };
        let cut = match self
            .core
            .writer
            .capture_head_and_subscribe(&admitted.entry.log_key)
            .await
        {
            Ok(Some(cut)) => cut,
            Ok(None) => return ended(StreamEnding::Refused),
            Err(error) => return ended(StreamEnding::Unavailable(unavailable_reason(error))),
        };
        let Ok(wire_history) = cut.history_id.as_str().parse::<HistoryId>() else {
            return ended(StreamEnding::Unavailable(
                UnavailableReason::StoreUnavailable,
            ));
        };
        let from = match self
            .follow_from(
                &admitted.entry.log_key,
                &request.start,
                &wire_history,
                cut.durable_head,
            )
            .await
        {
            Ok(from) => from,
            Err(ending) => return ended(ending),
        };
        #[cfg(feature = "test-support")]
        drop(self.core.gate.follow_join_hold().pass().await);
        ReadFollow::start(AdmittedFollow {
            writer: Arc::clone(&self.core.writer),
            gate: Arc::clone(&self.core.gate),
            clock: Arc::clone(&self.core.clock),
            fence: admitted.fence,
            address,
            wire_history,
            cut,
            from,
            max_bytes: usize::try_from(request.max_bytes.get()).unwrap_or(usize::MAX),
            limits: self.core.limits,
        })
    }

    fn release_under(&self, admitted: &AdmittedSession) -> FollowRelease {
        FollowRelease {
            gate: Arc::clone(&self.core.gate),
            fence: admitted.fence.clone(),
        }
    }

    /// A follow that ended at admission: an ending after authorization keeps its authority.
    fn stream_ending(&self, ended: Ended) -> (StreamEnding, Option<FollowRelease>) {
        match ended {
            Ended::Refused => (StreamEnding::Refused, None),
            Ended::BeforeLookup(reason) => (StreamEnding::Unavailable(reason), None),
            Ended::Authorized(end) => {
                let AuthorizedEnd { ending, fence } = *end;
                let ending = match ending {
                    AuthorizedSessionEnding::StartAgain { reason, .. } => {
                        StreamEnding::StartAgain(reason)
                    }
                    AuthorizedSessionEnding::Unavailable { reason, .. } => {
                        StreamEnding::Unavailable(reason)
                    }
                    AuthorizedSessionEnding::Success { .. }
                    | AuthorizedSessionEnding::CancelledOrTimedOut { .. } => {
                        StreamEnding::CancelledOrTimedOut
                    }
                };
                let release = FollowRelease {
                    gate: Arc::clone(&self.core.gate),
                    fence,
                };
                (ending, Some(release))
            }
        }
    }

    /// Where a follow of `session` starts, checked against the join's history and head.
    async fn follow_from(
        &self,
        session: &SessionLogKey,
        start: &FollowStart,
        current: &HistoryId,
        head: u64,
    ) -> Result<FollowFrom, StreamEnding> {
        let position_unknown = StreamEnding::StartAgain(StartAgainReason::PositionUnknown);
        match start {
            FollowStart::AfterPage { history_id, as_of }
            | FollowStart::AfterPosition {
                position:
                    SessionPosition::SavedHistory {
                        history_id,
                        event: as_of,
                    },
            } => {
                if history_id != current {
                    return Err(self.other_history(session, history_id).await);
                }
                if as_of.get() > head {
                    return Err(position_unknown);
                }
                Ok(FollowFrom::After(as_of.get()))
            }
            FollowStart::AfterPosition {
                position:
                    SessionPosition::InMemoryRun {
                        router_run_id,
                        event,
                    },
            } => {
                if *router_run_id != self.core.router_run_id {
                    return Err(StreamEnding::StartAgain(StartAgainReason::RunRestarted));
                }
                if event.get() > head {
                    return Err(position_unknown);
                }
                Ok(FollowFrom::After(event.get()))
            }
            FollowStart::BaselineAsOf { as_of } => match as_of {
                Some(as_of) if as_of.get() > head => Err(position_unknown),
                Some(as_of) => Ok(FollowFrom::Baseline(as_of.get())),
                None => Ok(FollowFrom::Baseline(head)),
            },
        }
    }

    /// A reader named a history other than the session's current one: one of this session's
    /// replaced histories, or unknown. Another session's history, replaced or not, reads as
    /// unknown, so a follow learns nothing about a session it does not follow.
    async fn other_history(&self, session: &SessionLogKey, named: &HistoryId) -> StreamEnding {
        let Some(named) = SessionLogHistoryId::from_wire(named.as_str()) else {
            return StreamEnding::StartAgain(StartAgainReason::PositionUnknown);
        };
        match self.core.writer.history_standing(session, &named).await {
            Ok(Some(standing)) if standing.replaced => {
                StreamEnding::StartAgain(StartAgainReason::HistoryReplaced)
            }
            Ok(_) => StreamEnding::StartAgain(StartAgainReason::PositionUnknown),
            Err(error) => StreamEnding::Unavailable(unavailable_reason(error)),
        }
    }
}

impl SessionReadPort for ReadConnection {
    type Follow = ReadFollow;

    fn inspect(
        &self,
        principal: &VerifiedReadPrincipal,
        request: InspectRequest,
    ) -> impl Future<Output = InspectResponse> + Send {
        Box::pin(async move {
            let admitted_under = AdmittedAuthority::new();
            let address = request.address.clone();
            self.core
                .within_deadline(
                    &address,
                    self.inspect_now(principal, request, &admitted_under),
                    &admitted_under,
                )
                .await
        })
    }

    fn page(
        &self,
        principal: &VerifiedReadPrincipal,
        request: PageRequest,
    ) -> impl Future<Output = PageResponse> + Send {
        Box::pin(async move {
            let admitted_under = AdmittedAuthority::new();
            let address = request.address.clone();
            self.core
                .within_deadline(
                    &address,
                    self.page_now(principal, request, &admitted_under),
                    &admitted_under,
                )
                .await
        })
    }

    fn follow(
        &self,
        principal: &VerifiedReadPrincipal,
        request: FollowRequest,
    ) -> impl Future<Output = Self::Follow> + Send {
        Box::pin(self.follow_now(principal, request))
    }

    fn search(
        &self,
        principal: &VerifiedReadPrincipal,
        request: SearchRequest,
    ) -> impl Future<Output = SearchResponse> + Send {
        Box::pin(async move {
            let machine_id = self.core.machine_id.clone();
            router_clock::timeout(
                self.core.clock.as_ref(),
                self.core.limits.call_deadline,
                self.search_now(principal, request),
            )
            .await
            .unwrap_or(SearchResponse::Ending {
                ending: MachineReadEnding::CancelledOrTimedOut { machine_id },
            })
        })
    }

    fn waiting_approvals(
        &self,
        principal: &VerifiedReadPrincipal,
        request: WaitingApprovalsRequest,
    ) -> impl Future<Output = WaitingApprovalsResponse> + Send {
        Box::pin(async move {
            let admitted_under = AdmittedAuthority::new();
            let address = request.address.clone();
            self.core
                .within_deadline(
                    &address,
                    self.waiting_now(principal, request, &admitted_under),
                    &admitted_under,
                )
                .await
        })
    }
}
