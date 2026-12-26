//! Submit Raise and Stop through the same registered link and preserve Central's disposition.
use super::{
    APPROVAL_CALL_BUDGET, ApprovalLinkBridge, ApprovalLinkPort, ApprovalServiceTarget, CallKey,
    CallNotReached, CallSettlement, CentralCallSubmission, LinkAttempt, LinkAttemptDisposition,
    LinkCallAnswer, LinkCallRefusal, LinkDispatch, LiveDispatchTarget, MacWorkRpc, Raise,
    RaiseApprovalRpc, RunAuthority, StopApprovalRpc, StopRequest, WaitingRequestId,
    WeakCustodyCallbacks, WorkLinkEnrollment,
};
use central_link_protocol::MacWorkReply;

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
        let Some(LiveDispatchTarget {
            work_link,
            central_calls,
            callbacks,
        }) = self.lookup_live_and_callbacks(&authority, &call)
        else {
            return LinkDispatch::Immediate(LinkAttemptDisposition::NotReached);
        };
        let target = ApprovalServiceTarget {
            organization_id: work_link.enrollment().organization_id.clone(),
        };
        #[cfg(feature = "test-support")]
        {
            let observer = self.lock().raise_observer.clone();
            if let Some(observer) = observer {
                observer(&request);
            }
        }
        let work_call = RaiseApprovalRpc::work_request(target, request);
        let deadline = self.clock.monotonic_now().after(APPROVAL_CALL_BUDGET);
        settle_submission(
            central_calls.submit_on(&work_link, work_call, deadline),
            callbacks,
            waiting_request,
            call,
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
        let Some(LiveDispatchTarget {
            work_link,
            central_calls,
            callbacks,
        }) = self.lookup_live_and_callbacks(&authority, &call)
        else {
            return LinkDispatch::Immediate(LinkAttemptDisposition::NotReached);
        };
        let target = ApprovalServiceTarget {
            organization_id: work_link.enrollment().organization_id.clone(),
        };
        let work_call = StopApprovalRpc::work_request(target, request);
        let deadline = self.clock.monotonic_now().after(APPROVAL_CALL_BUDGET);
        settle_submission(
            central_calls.submit_on(&work_link, work_call, deadline),
            callbacks,
            waiting_request,
            call,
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
