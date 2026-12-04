#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Connects `switchboard-approval-custody` to the real DEL-13 Central WebSocket link.

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use central_link_protocol::{
    LinkCallRefusal, MacCall, MacCallReply, MacWorkRpc,
    approval_rpc::{ApprovalServiceTarget, RaiseApprovalRpc, StopApprovalRpc},
};
use router_clock::RuntimeClock;
use switchboard_approval_custody::{
    ApprovalCustodyLinkCallbacks, ApprovalLinkPort, CallAttempt, CallKey, DeliverEndingReply,
    DialAttempt, LinkAttempt, LinkAttemptDisposition, LinkCallAnswer, LinkDispatch, Raise,
    RegisterRunReply, RouterRunId, RunAuthority, RunGateEvent, StopRequest, WaitingRequestId,
};
use switchboard_central_link::{
    central_call_lane::{
        CallSettlement, CentralCallHandle, CentralCallSubmission, RegisteredWorkLink,
    },
    lease_source::WorkLinkEnrollment,
    link_lane::{ConnectionAttempt, IncomingMacCall, MacCallHandle, RegisteredConnection},
    mac_call_lane::MacCallFeeder,
};
use tokio::sync::watch;

const APPROVAL_CALL_BUDGET: Duration = Duration::from_secs(30);

type CustodyCallbacks = Arc<dyn ApprovalCustodyLinkCallbacks<WorkLinkEnrollment, u64>>;

struct LiveDispatchTarget {
    work_link: RegisteredWorkLink,
    central_calls: CentralCallHandle,
    callbacks: CustodyCallbacks,
}

struct LiveApprovalConnection {
    conn_id: u64,
    work_link: RegisteredWorkLink,
    router_run: RouterRunId,
    central_calls: CentralCallHandle,
}

#[derive(Default)]
struct ApprovalLinkState {
    next_conn_id: u64,
    current: Option<LiveApprovalConnection>,
    callbacks: Option<CustodyCallbacks>,
}

/// Real DEL-13 link adapter implementing `ApprovalLinkPort` for Mac approval custody.
#[derive(Clone)]
pub struct ApprovalLinkBridge {
    clock: Arc<dyn RuntimeClock>,
    state: Arc<Mutex<ApprovalLinkState>>,
}

impl ApprovalLinkBridge {
    #[must_use]
    pub fn new(clock: Arc<dyn RuntimeClock>) -> Self {
        Self {
            clock,
            state: Arc::new(Mutex::new(ApprovalLinkState::default())),
        }
    }

    /// Connects the custody service's callback surface before starting `MessageSystem`.
    pub fn attach_callbacks(&self, callbacks: CustodyCallbacks) {
        self.lock().callbacks = Some(callbacks);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ApprovalLinkState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lookup_live_and_callbacks(
        &self,
        authority: &RunAuthority<WorkLinkEnrollment>,
        call: &CallKey<u64>,
    ) -> Option<LiveDispatchTarget> {
        let state = self.lock();
        let live = state.current.as_ref()?;
        if live.conn_id != call.link.connection
            || live.work_link.enrollment() != &authority.enrollment
            || live.router_run != authority.router_run
        {
            return None;
        }
        let callbacks = Arc::clone(state.callbacks.as_ref()?);
        Some(LiveDispatchTarget {
            work_link: live.work_link.clone(),
            central_calls: live.central_calls.clone(),
            callbacks,
        })
    }

    /// Handles one inbound `MacCall::DeliverEnding` call from Central, recording the claim
    /// in custody before sending `DeliverEndingReply::Received {}` on the link.
    pub(crate) fn handle_incoming_deliver_ending(&self, incoming: IncomingMacCall) {
        let MacCall::DeliverEnding(envelope) = *incoming.request else {
            let _ = incoming.answer.refuse(LinkCallRefusal::UnknownCall);
            return;
        };
        let target = envelope.target;
        let body = envelope.body;
        let resolved = {
            let state = self.lock();
            state
                .current
                .as_ref()
                .filter(|live| {
                    live.router_run == target.router_run
                        && live.work_link.enrollment().machine_id == target.machine_id
                        && live.work_link.enrollment().organization_id == target.organization_id
                        && live.work_link.enrollment().enrollment_id == target.enrollment_id
                })
                .and_then(|live| {
                    let callbacks = Arc::clone(state.callbacks.as_ref()?);
                    let authority = RunAuthority {
                        enrollment: live.work_link.enrollment().clone(),
                        router_run: live.router_run.clone(),
                    };
                    let link = LinkAttempt {
                        connection: live.conn_id,
                        dial: DialAttempt::new(live.conn_id),
                    };
                    Some((authority, link, callbacks))
                })
        };
        let Some((authority, link, callbacks)) = resolved else {
            let _ = incoming.answer.answer(MacCallReply::deliver_ending(
                target,
                DeliverEndingReply::HolderNotReady {},
            ));
            return;
        };
        let reply_target = target.clone();
        let answer = incoming.answer;
        let outcome = callbacks.handle_deliver_ending_boxed(
            authority,
            link,
            body,
            Box::new(move |reply| {
                let _ = answer.answer(MacCallReply::deliver_ending(reply_target, reply));
            }),
        );
        if outcome.is_none() {
            // Stale/discarded link admission; the link closes or drops the stale call.
            tracing::debug!("discarded DeliverEnding for non-current approval link attempt");
        }
    }

    /// Watches one `MessageUnit` generation's registered connection state and forwards
    /// exact run-gate transitions and inbound `DeliverEnding` calls to approval custody.
    pub(crate) async fn run_generation(
        &self,
        mut registered_rx: watch::Receiver<Option<RegisteredConnection>>,
        central_calls: CentralCallHandle,
        mac_calls: MacCallHandle,
        schedule_feeder: Option<MacCallFeeder>,
        mut shutdown: watch::Receiver<bool>,
    ) {
        let mut active: Option<(u64, WorkLinkEnrollment, ConnectionAttempt)> = None;
        let mut last_enrollment: Option<WorkLinkEnrollment> = None;

        // Process any already-published registration state immediately.
        self.sync_registered(
            registered_rx.borrow_and_update().clone(),
            &central_calls,
            schedule_feeder.as_ref(),
            &mut active,
            &mut last_enrollment,
        );

        loop {
            tokio::select! {
                biased;
                _ = shutdown.wait_for(|stopped| *stopped) => {
                    self.end_generation(&mut active, &mut last_enrollment, schedule_feeder.as_ref());
                    return;
                }
                changed = registered_rx.changed() => {
                    if changed.is_err() {
                        self.end_generation(&mut active, &mut last_enrollment, schedule_feeder.as_ref());
                        return;
                    }
                    let snapshot = registered_rx.borrow_and_update().clone();
                    self.sync_registered(
                        snapshot,
                        &central_calls,
                        schedule_feeder.as_ref(),
                        &mut active,
                        &mut last_enrollment,
                    );
                }
                incoming = mac_calls.next_call() => {
                    let Some(call) = incoming else {
                        self.end_generation(&mut active, &mut last_enrollment, schedule_feeder.as_ref());
                        return;
                    };
                    if matches!(call.request.as_ref(), MacCall::DeliverEnding(_)) {
                        self.handle_incoming_deliver_ending(call);
                    } else if matches!(call.request.as_ref(), MacCall::StartScheduleRun(_)) {
                        if let Some(feeder) = &schedule_feeder {
                            if !feeder.forward(call) {
                                tracing::debug!(
                                    "dropped StartScheduleRun because schedule feeder closed"
                                );
                            }
                        } else {
                            let _ = call.answer.refuse(LinkCallRefusal::UnknownCall);
                        }
                    } else {
                        let _ = call.answer.refuse(LinkCallRefusal::UnknownCall);
                    }
                }
            }
        }
    }

    fn sync_registered(
        &self,
        snapshot: Option<RegisteredConnection>,
        central_calls: &CentralCallHandle,
        schedule_feeder: Option<&MacCallFeeder>,
        active: &mut Option<(u64, WorkLinkEnrollment, ConnectionAttempt)>,
        last_enrollment: &mut Option<WorkLinkEnrollment>,
    ) {
        match snapshot {
            Some(registered) => {
                let Ok(work_link) = central_calls.registered_work_link() else {
                    return;
                };
                let physical_conn = registered.admitted().connection.clone();
                if let Some((_, _, existing_conn)) = active.as_ref()
                    && existing_conn == &physical_conn
                {
                    return;
                }
                if let Some((prev_id, _, prev_physical)) = active.take() {
                    if let Some(feeder) = schedule_feeder {
                        feeder.close_connection(&prev_physical);
                    }
                    self.emit_connection_lost(prev_id);
                }
                if let Some(feeder) = schedule_feeder {
                    feeder.open_connection(physical_conn.clone());
                }
                let enrollment = work_link.enrollment().clone();
                let router_run = registered.router_run().clone();
                let (conn_id, callbacks) = {
                    let mut state = self.lock();
                    state.next_conn_id = state.next_conn_id.saturating_add(1);
                    let conn_id = state.next_conn_id;
                    state.current = Some(LiveApprovalConnection {
                        conn_id,
                        work_link,
                        router_run: router_run.clone(),
                        central_calls: central_calls.clone(),
                    });
                    (conn_id, state.callbacks.clone())
                };
                *last_enrollment = Some(enrollment.clone());
                *active = Some((conn_id, enrollment.clone(), physical_conn));

                if let Some(callbacks) = callbacks {
                    let authority = RunAuthority {
                        enrollment,
                        router_run,
                    };
                    let link = LinkAttempt {
                        connection: conn_id,
                        dial: DialAttempt::new(conn_id),
                    };
                    let reg_call = CallKey {
                        link: link.clone(),
                        attempt: CallAttempt::new(1),
                    };
                    callbacks.begin_run_authority_callback(authority.clone());
                    callbacks.on_run_gate_event_callback(RunGateEvent::DialStarted {
                        link: link.clone(),
                    });
                    callbacks.on_run_gate_event_callback(RunGateEvent::Welcome { authority, link });
                    callbacks.on_run_gate_event_callback(RunGateEvent::PublishRegistration {
                        call: reg_call.clone(),
                    });
                    callbacks.on_run_gate_event_callback(RunGateEvent::RegistrationReply {
                        call: reg_call,
                        reply: RegisterRunReply::Registered {},
                    });
                }
            }
            None => {
                if let Some((prev_id, _, prev_physical)) = active.take() {
                    if let Some(feeder) = schedule_feeder {
                        feeder.close_connection(&prev_physical);
                    }
                    self.emit_connection_lost(prev_id);
                }
            }
        }
    }

    fn emit_connection_lost(&self, conn_id: u64) {
        let callbacks = {
            let mut state = self.lock();
            if state
                .current
                .as_ref()
                .is_some_and(|live| live.conn_id == conn_id)
            {
                state.current = None;
            }
            state.callbacks.clone()
        };
        if let Some(callbacks) = callbacks {
            callbacks.on_run_gate_event_callback(RunGateEvent::ConnectionLost {
                link: LinkAttempt {
                    connection: conn_id,
                    dial: DialAttempt::new(conn_id),
                },
            });
        }
    }

    fn end_generation(
        &self,
        active: &mut Option<(u64, WorkLinkEnrollment, ConnectionAttempt)>,
        last_enrollment: &mut Option<WorkLinkEnrollment>,
        schedule_feeder: Option<&MacCallFeeder>,
    ) {
        if let Some((prev_id, _, prev_physical)) = active.take() {
            if let Some(feeder) = schedule_feeder {
                feeder.close_connection(&prev_physical);
            }
            let mut state = self.lock();
            if state
                .current
                .as_ref()
                .is_some_and(|live| live.conn_id == prev_id)
            {
                state.current = None;
            }
        }
        if let Some(enrollment) = last_enrollment.take()
            && let Some(callbacks) = self.lock().callbacks.clone()
        {
            callbacks.on_run_gate_event_callback(RunGateEvent::AuthenticatedEnrollmentEnded {
                enrollment,
            });
        }
    }
}

impl ApprovalLinkPort for ApprovalLinkBridge {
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
        let work_call = RaiseApprovalRpc::work_request(target, request);
        let deadline = self.clock.monotonic_now().after(APPROVAL_CALL_BUDGET);
        match central_calls.submit_on(&work_link, work_call, deadline) {
            CentralCallSubmission::Accepted(accepted) => {
                tokio::spawn(async move {
                    let disposition = match accepted.resolve().await {
                        CallSettlement::Answered(reply) => {
                            match RaiseApprovalRpc::take_work_reply(*reply) {
                                Some(typed) => {
                                    LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(typed))
                                }
                                None => LinkAttemptDisposition::AnswerLost,
                            }
                        }
                        CallSettlement::NotReached(_) => LinkAttemptDisposition::NotReached,
                        CallSettlement::AnswerLost(_) | CallSettlement::RefusedByCentral(_) => {
                            LinkAttemptDisposition::AnswerLost
                        }
                    };
                    callbacks.on_attempt_settled_callback(&waiting_request, call, disposition);
                });
                LinkDispatch::InFlight
            }
            CentralCallSubmission::RefusedByLink(_) | CentralCallSubmission::NotReached(_) => {
                LinkDispatch::Immediate(LinkAttemptDisposition::NotReached)
            }
        }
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
        match central_calls.submit_on(&work_link, work_call, deadline) {
            CentralCallSubmission::Accepted(accepted) => {
                tokio::spawn(async move {
                    let disposition = match accepted.resolve().await {
                        CallSettlement::Answered(reply) => {
                            match StopApprovalRpc::take_work_reply(*reply) {
                                Some(typed) => {
                                    LinkAttemptDisposition::Answered(LinkCallAnswer::Stop(typed))
                                }
                                None => LinkAttemptDisposition::AnswerLost,
                            }
                        }
                        CallSettlement::NotReached(_) => LinkAttemptDisposition::NotReached,
                        CallSettlement::AnswerLost(_) | CallSettlement::RefusedByCentral(_) => {
                            LinkAttemptDisposition::AnswerLost
                        }
                    };
                    callbacks.on_attempt_settled_callback(&waiting_request, call, disposition);
                });
                LinkDispatch::InFlight
            }
            CentralCallSubmission::RefusedByLink(_) | CentralCallSubmission::NotReached(_) => {
                LinkDispatch::Immediate(LinkAttemptDisposition::NotReached)
            }
        }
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
