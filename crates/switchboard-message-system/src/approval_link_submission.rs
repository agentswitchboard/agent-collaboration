//! Submit Raise and Stop through the same registered link and preserve Central's disposition.
use central_link_protocol::{MacWorkCall, MacWorkReply};

use super::{
    APPROVAL_CALL_BUDGET, ApprovalLinkBridge, ApprovalLinkPort, ApprovalServiceTarget, CallKey,
    CallNotReached, CallSettlement, CentralCallSubmission, LinkAttempt, LinkAttemptDisposition,
    LinkCallAnswer, LinkCallRefusal, LinkDispatch, MacWorkRpc, PendingPlaceReservation, Raise,
    RaiseApprovalRpc, ReservedPlace, RunAuthority, StopApprovalRpc, StopRequest, WaitingPlaceSlot,
    WaitingRequestId, WeakCustodyCallbacks, WorkLinkEnrollment,
};

pub(super) async fn wait_pending(
    pending: &mut Option<(u64, PendingPlaceReservation)>,
) -> (u64, Option<ReservedPlace>) {
    match pending {
        Some((conn_id, reservation)) => (*conn_id, reservation.recv().await),
        None => std::future::pending().await,
    }
}

fn refusal_disposition(reason: LinkCallRefusal) -> LinkAttemptDisposition {
    match reason {
        LinkCallRefusal::CentralFault => LinkAttemptDisposition::CentralFault,
        // The authenticated close and lease refresh carry the actual authority change.
        LinkCallRefusal::AuthorityLapsed { .. } => LinkAttemptDisposition::AuthorityLapsed,
        LinkCallRefusal::UnknownCall
        | LinkCallRefusal::WrongTarget
        | LinkCallRefusal::NotPermitted
        | LinkCallRefusal::SessionProofNotAccepted => {
            tracing::error!(?reason, "invalid approval call");
            LinkAttemptDisposition::InvalidCall
        }
    }
}

impl ApprovalLinkBridge {
    pub(super) fn try_submit_live_call(
        &self,
        authority: &RunAuthority<WorkLinkEnrollment>,
        call: &CallKey<u64>,
        build_request: impl FnOnce(ApprovalServiceTarget) -> MacWorkCall,
    ) -> Option<(CentralCallSubmission, WeakCustodyCallbacks)> {
        let mut state = self.lock();
        let live = state.current.as_ref()?;
        if live.conn_id != call.link.connection
            || live.work_link.enrollment() != &authority.enrollment
            || live.router_run != authority.router_run
        {
            return None;
        }
        let callbacks = state.callbacks.as_ref().cloned()?;
        let work_link = live.work_link.clone();
        let central_calls = live.central_calls.clone();
        let target = ApprovalServiceTarget {
            organization_id: work_link.enrollment().organization_id.clone(),
        };
        let work_call = build_request(target);
        let deadline = self.clock.monotonic_now().after(APPROVAL_CALL_BUDGET);
        let submission = if let Some(place) = state.held.take() {
            central_calls.submit_with_place(place, &work_link, work_call, deadline)
        } else {
            central_calls.submit_if_place_free(&work_link, work_call, deadline)
        };
        if matches!(
            submission,
            CentralCallSubmission::NotReached(CallNotReached::LaneFull)
        ) && matches!(state.waiting, WaitingPlaceSlot::Empty)
            && let Ok(pending) = central_calls.reserve_place(&work_link)
        {
            state.waiting = WaitingPlaceSlot::Queued(pending);
            self.retry_changed.notify_one();
        }
        Some((submission, callbacks))
    }

    fn submit_approval_call(
        &self,
        waiting_request: WaitingRequestId,
        authority: &RunAuthority<WorkLinkEnrollment>,
        call: CallKey<u64>,
        build_request: impl FnOnce(ApprovalServiceTarget) -> MacWorkCall,
        decode: fn(MacWorkReply) -> Option<LinkCallAnswer>,
    ) -> LinkDispatch {
        let Some((submission, callbacks)) =
            self.try_submit_live_call(authority, &call, build_request)
        else {
            return LinkDispatch::Immediate(LinkAttemptDisposition::NotReached);
        };
        settle_submission(submission, callbacks, waiting_request, call, decode)
    }
}

impl ApprovalLinkPort for ApprovalLinkBridge {
    fn retry_now(&self) -> router_clock::ClockInstant {
        self.clock.monotonic_now()
    }

    fn retry_schedule_changed(&self) {
        self.retry_changed.notify_one();
    }

    type Enrollment = WorkLinkEnrollment;
    type Connection = u64;

    fn send_raise(
        &self,
        waiting_request: WaitingRequestId,
        authority: RunAuthority<Self::Enrollment>,
        call: CallKey<Self::Connection>,
        request: Raise,
    ) -> LinkDispatch {
        #[cfg(feature = "test-support")]
        {
            let observer = {
                let state = self.lock();
                state
                    .current
                    .as_ref()
                    .filter(|live| {
                        live.conn_id == call.link.connection
                            && live.work_link.enrollment() == &authority.enrollment
                            && live.router_run == authority.router_run
                    })
                    .and_then(|_| state.raise_observer.clone())
            };
            if let Some(observer) = observer {
                observer(&request);
            }
        }
        self.submit_approval_call(
            waiting_request,
            &authority,
            call,
            |target| RaiseApprovalRpc::work_request(target, request),
            |reply| RaiseApprovalRpc::take_work_reply(reply).map(LinkCallAnswer::Raise),
        )
    }

    fn send_stop(
        &self,
        waiting_request: WaitingRequestId,
        authority: RunAuthority<Self::Enrollment>,
        call: CallKey<Self::Connection>,
        request: StopRequest,
    ) -> LinkDispatch {
        self.submit_approval_call(
            waiting_request,
            &authority,
            call,
            |target| StopApprovalRpc::work_request(target, request),
            |reply| StopApprovalRpc::take_work_reply(reply).map(LinkCallAnswer::Stop),
        )
    }

    fn retire_connection(&self, link: LinkAttempt<Self::Connection>) {
        let target = {
            let state = self.lock();
            state
                .current
                .as_ref()
                .filter(|live| live.conn_id == link.connection)
                .map(|live| (live.central_calls.clone(), live.work_link.clone()))
        };
        if let Some((central_calls, work_link)) = target {
            central_calls.request_retirement(&work_link);
        }
    }
}

fn settle_submission(
    submission: CentralCallSubmission,
    callbacks: WeakCustodyCallbacks,
    waiting_request: WaitingRequestId,
    call: CallKey<u64>,
    decode: fn(MacWorkReply) -> Option<LinkCallAnswer>,
) -> LinkDispatch {
    match submission {
        CentralCallSubmission::Accepted(accepted) => {
            tokio::spawn(async move {
                let disposition = match accepted.resolve().await {
                    CallSettlement::Answered(reply) => decode(*reply).map_or(
                        LinkAttemptDisposition::AnswerLost,
                        LinkAttemptDisposition::Answered,
                    ),
                    CallSettlement::NotReached(CallNotReached::InvalidFrame) => {
                        LinkAttemptDisposition::InvalidCall
                    }
                    CallSettlement::NotReached(_) => LinkAttemptDisposition::NotReached,
                    CallSettlement::AnswerLost(_) => LinkAttemptDisposition::AnswerLost,
                    CallSettlement::RefusedByCentral(reason) => refusal_disposition(reason),
                };
                if let Some(callbacks) = callbacks.upgrade() {
                    callbacks.on_attempt_settled_callback(&waiting_request, call, disposition);
                }
            });
            LinkDispatch::InFlight
        }
        CentralCallSubmission::NotReached(CallNotReached::LaneFull) => LinkDispatch::CapacityFull,
        CentralCallSubmission::NotReached(CallNotReached::InvalidFrame) => {
            LinkDispatch::Immediate(LinkAttemptDisposition::InvalidCall)
        }
        CentralCallSubmission::RefusedByLink(_) | CentralCallSubmission::NotReached(_) => {
            LinkDispatch::Immediate(LinkAttemptDisposition::NotReached)
        }
    }
}
