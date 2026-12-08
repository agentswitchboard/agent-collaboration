//! One reader connection's five read calls. Each is admitted in the service's one order and
//! every reply is released through the revocation gate. None starts or loads a session.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use switchboard_session_calls::{
    AuthorizedSessionEnding, FollowRequest, FollowStart, InspectBody, InspectRequest,
    InspectResponse, MachineReadEnding, PageRequest, PageResponse, PageSelector, SearchRequest,
    SearchResponse, SearchSelector, SessionCallResponse, SessionPosition, SessionReadEnding,
    SessionReadiness, SessionTargetError, StartAgainReason, UnavailableReason,
    WaitingApprovalsRequest, WaitingApprovalsResponse,
};
use switchboard_session_log::SessionLogHistoryId;
use switchboard_session_ports::{SessionReadPort, VerifiedReadPrincipal};
use workspace_ids::{HistoryId, PinId, SessionReadAddress};

use crate::approval_history::WaitsCut;
use crate::follow_queue::StreamEnding;
use crate::follow_stream::{AdmittedFollow, FollowFrom, ReadFollow};
use crate::page_reader::{PageCut, PageOutcome, PageSlice};
use crate::pin_table::{ConnectionId, PinLookup, PinnedCut};
use crate::read_authorization::authorize_search;
use crate::read_core::{
    AdmittedSession, Ended, ReadCore, serves, store_unavailable, unavailable_reason,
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

/// The one refusal: the same bytes for every reason.
fn refused<Body>() -> SessionCallResponse<Body> {
    SessionCallResponse::Ending {
        ending: SessionReadEnding::Refused,
    }
}

fn authorized_ending<Body>(ending: AuthorizedSessionEnding) -> SessionCallResponse<Body> {
    SessionCallResponse::Ending {
        ending: SessionReadEnding::Authorized { ending },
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

    fn take_pin(
        &self,
        principal: &VerifiedReadPrincipal,
        address: &SessionReadAddress,
        admitted: &AdmittedSession,
        pin_id: PinId,
    ) -> Option<PinId> {
        let now = self.core.now();
        self.core
            .pins
            .take(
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
            PinLookup::Missing | PinLookup::Expired => {
                Err(Ended::Authorized(AuthorizedSessionEnding::StartAgain {
                    address: address.clone(),
                    reason: StartAgainReason::PinExpired,
                }))
            }
            PinLookup::Found(cut) if !self.core.gate.holds(&cut.fence) => Err(Ended::Refused),
            PinLookup::Found(cut) if cut.history_id != admitted.head.history_id => {
                Err(Ended::Authorized(AuthorizedSessionEnding::StartAgain {
                    address: address.clone(),
                    reason: StartAgainReason::HistoryReplaced,
                }))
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
        authorized: &AtomicBool,
    ) -> InspectResponse {
        let address = &request.address;
        let admitted = match self
            .core
            .admit(principal, address, request.read_version, authorized)
            .await
        {
            Ok(admitted) => admitted,
            Err(ended) => return ended.into_response(&self.core.machine_id),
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
        authorized: &AtomicBool,
    ) -> PageResponse {
        let address = &request.address;
        let admitted = match self
            .core
            .admit(principal, address, request.read_version, authorized)
            .await
        {
            Ok(admitted) => admitted,
            Err(ended) => return ended.into_response(&self.core.machine_id),
        };
        let (found, slice) = match &request.selector {
            PageSelector::Newest => {
                let Some(pin_id) = self
                    .mint()
                    .and_then(|pin_id| self.take_pin(principal, address, &admitted, pin_id))
                else {
                    return refused();
                };
                let found = FoundPin {
                    pin_id,
                    history_id: admitted.head.history_id.clone(),
                    as_of: admitted.head.newest_event_number,
                };
                (found, PageSlice::Newest)
            }
            PageSelector::OlderThan { pin_id, before } => {
                match self.continue_pin(principal, address, &admitted, pin_id) {
                    Ok(found) => (found, PageSlice::OlderThan(*before)),
                    Err(ended) => return ended.into_response(&self.core.machine_id),
                }
            }
            PageSelector::NewerThan { pin_id, after } => {
                match self.continue_pin(principal, address, &admitted, pin_id) {
                    Ok(found) => (found, PageSlice::NewerThan(*after)),
                    Err(ended) => return ended.into_response(&self.core.machine_id),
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
        match outcome {
            Ok(PageOutcome::Page(body)) => self.release(&admitted, ok(address, body)).await,
            Ok(PageOutcome::TooLarge { needed_bytes }) => {
                self.release(
                    &admitted,
                    SessionCallResponse::TargetError {
                        address: address.clone(),
                        error: SessionTargetError::ItemTooLarge { needed_bytes },
                    },
                )
                .await
            }
            Err(_) => authorized_ending(store_unavailable(address)),
        }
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
        let response = match outcome {
            Ok(None) => hit_expired(),
            Ok(Some(PageOutcome::TooLarge { needed_bytes })) => SessionCallResponse::TargetError {
                address: address.clone(),
                error: SessionTargetError::ItemTooLarge { needed_bytes },
            },
            // The fresh pin is held only once the page is answered.
            Ok(Some(PageOutcome::Page(body))) => {
                if self
                    .take_pin(principal, address, admitted, pin_id)
                    .is_none()
                {
                    return refused();
                }
                ok(address, body)
            }
            Err(_) => return authorized_ending(store_unavailable(address)),
        };
        self.release(admitted, response).await
    }

    async fn waiting_now(
        &self,
        principal: &VerifiedReadPrincipal,
        request: WaitingApprovalsRequest,
        authorized: &AtomicBool,
    ) -> WaitingApprovalsResponse {
        let address = &request.address;
        let admitted = match self
            .core
            .admit(principal, address, request.read_version, authorized)
            .await
        {
            Ok(admitted) => admitted,
            Err(ended) => return ended.into_response(&self.core.machine_id),
        };
        let found = match self.continue_pin(principal, address, &admitted, &request.pin_id) {
            Ok(found) => found,
            Err(ended) => return ended.into_response(&self.core.machine_id),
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
            Err(_) => authorized_ending(store_unavailable(address)),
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
        let authorized = AtomicBool::new(false);
        let admitted = match self
            .core
            .admit(principal, &address, request.read_version, &authorized)
            .await
        {
            Ok(admitted) => admitted,
            Err(ended) => return ReadFollow::ended(address, stream_ending(ended)),
        };
        let cut = match self
            .core
            .writer
            .capture_head_and_subscribe(&admitted.entry.log_key)
            .await
        {
            Ok(Some(cut)) => cut,
            Ok(None) => return ReadFollow::ended(address, StreamEnding::Refused),
            Err(error) => {
                return ReadFollow::ended(
                    address,
                    StreamEnding::Unavailable(unavailable_reason(error)),
                );
            }
        };
        let Ok(wire_history) = cut.history_id.as_str().parse::<HistoryId>() else {
            return ReadFollow::ended(
                address,
                StreamEnding::Unavailable(UnavailableReason::StoreUnavailable),
            );
        };
        let from = match self
            .follow_from(&request.start, &wire_history, cut.durable_head)
            .await
        {
            Ok(from) => from,
            Err(ending) => return ReadFollow::ended(address, ending),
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

    /// Where a follow starts, checked against the join's history and head.
    async fn follow_from(
        &self,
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
                    return Err(self.other_history(history_id).await);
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

    /// A reader named a history other than the session's current one: replaced, or never
    /// issued by this Router.
    async fn other_history(&self, named: &HistoryId) -> StreamEnding {
        let Some(named) = SessionLogHistoryId::from_wire(named.as_str()) else {
            return StreamEnding::StartAgain(StartAgainReason::PositionUnknown);
        };
        match self.core.writer.history_standing(&named).await {
            Ok(Some(standing)) if standing.replaced => {
                StreamEnding::StartAgain(StartAgainReason::HistoryReplaced)
            }
            Ok(_) => StreamEnding::StartAgain(StartAgainReason::PositionUnknown),
            Err(error) => StreamEnding::Unavailable(unavailable_reason(error)),
        }
    }
}

fn stream_ending(ended: Ended) -> StreamEnding {
    match ended {
        Ended::Refused => StreamEnding::Refused,
        Ended::BeforeLookup(reason) => StreamEnding::Unavailable(reason),
        Ended::Authorized(ending) => match ending {
            AuthorizedSessionEnding::StartAgain { reason, .. } => StreamEnding::StartAgain(reason),
            AuthorizedSessionEnding::Unavailable { reason, .. } => {
                StreamEnding::Unavailable(reason)
            }
            AuthorizedSessionEnding::Success { .. }
            | AuthorizedSessionEnding::CancelledOrTimedOut { .. } => {
                StreamEnding::CancelledOrTimedOut
            }
        },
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
            let authorized = AtomicBool::new(false);
            let address = request.address.clone();
            self.core
                .within_deadline(
                    &address,
                    self.inspect_now(principal, request, &authorized),
                    &authorized,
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
            let authorized = AtomicBool::new(false);
            let address = request.address.clone();
            self.core
                .within_deadline(
                    &address,
                    self.page_now(principal, request, &authorized),
                    &authorized,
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
            let authorized = AtomicBool::new(false);
            let address = request.address.clone();
            self.core
                .within_deadline(
                    &address,
                    self.waiting_now(principal, request, &authorized),
                    &authorized,
                )
                .await
        })
    }
}
