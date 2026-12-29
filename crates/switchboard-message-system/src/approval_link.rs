#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Connects `switchboard-approval-custody` to the real DEL-13 Central WebSocket link.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Duration,
};

use central_link_protocol::{
    LinkCallRefusal, MacCall, MacCallReply, MacWorkRpc,
    approval_rpc::{
        ApprovalHolderTarget, ApprovalServiceTarget, RaiseApprovalRpc, StopApprovalRpc,
    },
};
use router_clock::RuntimeClock;
use switchboard_approval_custody::{
    ApprovalCustodyLinkCallbacks, ApprovalLinkPort, CallAttempt, CallKey, DeliverEndingReply,
    DialAttempt, LinkAttempt, LinkAttemptDisposition, LinkCallAnswer, LinkDispatch, Raise,
    RegisterRunReply, RouterRunId, RunAuthority, RunGateEvent, StopRequest, WaitingRequestId,
};
use switchboard_central_link::{
    central_call_lane::{
        CallNotReached, CallSettlement, CentralCallHandle, CentralCallSubmission,
        PendingPlaceReservation, RegisteredWorkLink, ReservedPlace,
    },
    lease_source::WorkLinkEnrollment,
    link_lane::{ConnectionAttempt, IncomingMacCall, MacCallHandle, RegisteredConnection},
    mac_call_lane::MacCallFeeder,
};
use tokio::sync::watch;

const APPROVAL_CALL_BUDGET: Duration = Duration::from_secs(30);
const MAX_KNOWN_CONNECTIONS: usize = 64;

type WeakCustodyCallbacks = Weak<dyn ApprovalCustodyLinkCallbacks<WorkLinkEnrollment, u64>>;
type StrongCustodyCallbacks = Arc<dyn ApprovalCustodyLinkCallbacks<WorkLinkEnrollment, u64>>;

/// Test support: sees each Raise at the moment the bridge hands it to the live link, before
/// Central can receive it, so a test can observe what was already saved at that instant.
#[cfg(feature = "test-support")]
pub type RaiseAtBridgeObserver = Arc<dyn Fn(&Raise) + Send + Sync>;

struct LiveApprovalConnection {
    conn_id: u64,
    work_link: RegisteredWorkLink,
    router_run: RouterRunId,
    central_calls: CentralCallHandle,
}

struct KnownApprovalConnection<Phys = ConnectionAttempt> {
    physical: Phys,
    conn_id: u64,
    enrollment: WorkLinkEnrollment,
    router_run: RouterRunId,
}

fn resolve_known_connection<Phys: PartialEq>(
    known_connections: &VecDeque<KnownApprovalConnection<Phys>>,
    incoming_physical: &Phys,
    incoming_run: &RouterRunId,
    target: &ApprovalHolderTarget,
) -> Option<(RunAuthority<WorkLinkEnrollment>, LinkAttempt<u64>)> {
    known_connections
        .iter()
        .rev()
        .find(|known| &known.physical == incoming_physical)
        .filter(|known| {
            &known.router_run == incoming_run
                && known.router_run == target.router_run
                && known.enrollment.machine_id == target.machine_id
                && known.enrollment.organization_id == target.organization_id
                && known.enrollment.enrollment_id == target.enrollment_id
        })
        .map(|known| {
            (
                RunAuthority {
                    enrollment: known.enrollment.clone(),
                    router_run: known.router_run.clone(),
                },
                LinkAttempt {
                    connection: known.conn_id,
                    dial: DialAttempt::new(known.conn_id),
                },
            )
        })
}

/// Pairing rule with `run_generation`'s local `pending_reservation`:
/// `Awaiting(conn_id)` holds iff `run_generation` still owns `pending_reservation = Some((conn_id, _))`
/// for the current connection `conn_id`. Any arm that drops `pending_reservation` must also clear
/// `state.waiting` (`end_generation`, `emit_connection_lost`, `sync_registered` replacing `current`,
/// or the `wait_pending` arm), and any early return that keeps `active` unchanged must keep
/// `pending_reservation` alive.
#[derive(Default)]
enum WaitingPlaceSlot {
    #[default]
    Empty,
    Queued(PendingPlaceReservation),
    Awaiting(u64),
}

#[derive(Default)]
struct ApprovalLinkState {
    next_conn_id: u64,
    current: Option<LiveApprovalConnection>,
    held: Option<ReservedPlace>,
    waiting: WaitingPlaceSlot,
    known_connections: VecDeque<KnownApprovalConnection>,
    callbacks: Option<WeakCustodyCallbacks>,
    #[cfg(feature = "test-support")]
    raise_observer: Option<RaiseAtBridgeObserver>,
}

impl ApprovalLinkState {
    fn take_place_slots(&mut self) -> (Option<ReservedPlace>, Option<PendingPlaceReservation>) {
        let held = self.held.take();
        let waiting = match std::mem::replace(&mut self.waiting, WaitingPlaceSlot::Empty) {
            WaitingPlaceSlot::Queued(pending) => Some(pending),
            WaitingPlaceSlot::Empty | WaitingPlaceSlot::Awaiting(_) => None,
        };
        (held, waiting)
    }
}

/// Real DEL-13 link adapter implementing `ApprovalLinkPort` for Mac approval custody.
#[derive(Clone)]
pub struct ApprovalLinkBridge {
    clock: Arc<dyn RuntimeClock>,
    state: Arc<Mutex<ApprovalLinkState>>,
    retry_changed: Arc<tokio::sync::Notify>,
}

impl ApprovalLinkBridge {
    #[must_use]
    pub fn new(clock: Arc<dyn RuntimeClock>) -> Self {
        Self {
            clock,
            state: Arc::new(Mutex::new(ApprovalLinkState::default())),
            retry_changed: Arc::default(),
        }
    }

    /// Connects the custody service's weak callback surface before starting `MessageSystem`.
    /// Storing a `Weak` reference breaks the `ApprovalCustodyService <-> ApprovalLinkBridge` cycle.
    pub fn attach_callbacks(&self, callbacks: WeakCustodyCallbacks) {
        self.lock().callbacks = Some(callbacks);
    }

    /// Returns the currently registered Router run ID when the DEL-13 approval link is live.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn current_router_run(&self) -> Option<RouterRunId> {
        self.lock()
            .current
            .as_ref()
            .map(|live| live.router_run.clone())
    }

    /// Test support: `observer` sees every later Raise as it is handed to the live link.
    #[cfg(feature = "test-support")]
    pub fn observe_raises_at_bridge(&self, observer: RaiseAtBridgeObserver) {
        self.lock().raise_observer = Some(observer);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ApprovalLinkState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn upgrade_callbacks(state: &ApprovalLinkState) -> Option<StrongCustodyCallbacks> {
        state.callbacks.as_ref().and_then(Weak::upgrade)
    }

    /// Handles one inbound `MacCall::DeliverEnding` call from Central, deriving the exact
    /// custody `LinkAttempt` from `incoming.connection` (never substituting the cached `current`)
    /// and recording the claim in custody before sending `DeliverEndingReply::Received {}`.
    pub(crate) fn handle_incoming_deliver_ending(&self, incoming: IncomingMacCall) {
        let MacCall::DeliverEnding(envelope) = *incoming.request else {
            let _ = incoming.answer.refuse(LinkCallRefusal::UnknownCall);
            return;
        };
        let target = envelope.target;
        let body = envelope.body;
        let incoming_physical = incoming.connection.admitted().connection.clone();
        let incoming_run = incoming.connection.router_run().clone();
        let resolved = {
            let state = self.lock();
            resolve_known_connection(
                &state.known_connections,
                &incoming_physical,
                &incoming_run,
                &target,
            )
            .and_then(|(authority, link)| {
                let callbacks = Self::upgrade_callbacks(&state)?;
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
        let reply_target = target;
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

    /// Test-support entry point driving `run_generation` against a caller-owned `CentralCallHandle`.
    #[cfg(feature = "test-support")]
    pub async fn run_generation_for_test(
        &self,
        registered_rx: watch::Receiver<Option<RegisteredConnection>>,
        central_calls: CentralCallHandle,
        mac_calls: MacCallHandle,
        shutdown: watch::Receiver<bool>,
    ) {
        self.run_generation(registered_rx, central_calls, mac_calls, None, shutdown)
            .await;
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
        use futures_util::StreamExt;
        let mut leases = lease_link::LeaseLink::default();
        let mut active: Option<(u64, WorkLinkEnrollment, ConnectionAttempt)> = None;
        let mut last_enrollment: Option<WorkLinkEnrollment> = None;
        let mut pending_reservation: Option<(u64, PendingPlaceReservation)> = None;

        // Process any already-published registration state immediately.
        self.sync_registered(
            registered_rx.borrow_and_update().clone(),
            &central_calls,
            schedule_feeder.as_ref(),
            &mut active,
            &mut last_enrollment,
        );

        loop {
            let stale_pending = {
                let mut state = self.lock();
                if pending_reservation.is_none() {
                    match std::mem::replace(&mut state.waiting, WaitingPlaceSlot::Empty) {
                        WaitingPlaceSlot::Queued(pending) => {
                            if let Some(conn_id) = state.current.as_ref().map(|live| live.conn_id) {
                                state.waiting = WaitingPlaceSlot::Awaiting(conn_id);
                                pending_reservation = Some((conn_id, pending));
                                None
                            } else {
                                Some(pending)
                            }
                        }
                        WaitingPlaceSlot::Awaiting(id) => {
                            state.waiting = WaitingPlaceSlot::Awaiting(id);
                            None
                        }
                        WaitingPlaceSlot::Empty => None,
                    }
                } else {
                    None
                }
            };
            drop(stale_pending);

            let callbacks = Self::upgrade_callbacks(&self.lock());
            let due = callbacks
                .as_ref()
                .and_then(|callbacks| callbacks.next_retry_deadline());
            drop(callbacks);
            let retry = async {
                if let Some(deadline) = due {
                    self.clock.sleep_until(deadline).await;
                } else {
                    std::future::pending::<()>().await;
                }
            };
            let lease_deadline = leases.next_deadline();
            let lease_timer = async {
                if let Some(deadline) = lease_deadline {
                    self.clock.sleep_until(deadline).await;
                } else {
                    std::future::pending::<()>().await;
                }
            };
            let has_pending = pending_reservation.is_some();
            tokio::select! {
                biased;
                _ = shutdown.wait_for(|stopped| *stopped) => {
                    drop(pending_reservation.take());
                    self.end_generation(&mut active, &mut last_enrollment, schedule_feeder.as_ref());
                    return;
                }
                changed = registered_rx.changed() => {
                    if changed.is_err() {
                        drop(pending_reservation.take());
                        self.end_generation(&mut active, &mut last_enrollment, schedule_feeder.as_ref());
                        return;
                    }
                    let snapshot = registered_rx.borrow_and_update().clone();
                    if let (Some((id, _, physical)), Some(registered)) = (&active, &snapshot)
                        && &registered.admitted().connection == physical
                        && central_calls.registered_work_link().is_ok_and(|link| link.connection() == physical)
                    {
                        let callbacks = Self::upgrade_callbacks(&self.lock());
                        if let Some(callbacks) = callbacks {
                            callbacks.accepted_renewal(id);
                        }
                        continue;
                    }
                    self.sync_registered(
                        snapshot,
                        &central_calls,
                        schedule_feeder.as_ref(),
                        &mut active,
                        &mut last_enrollment,
                    );
                    if let Some(current) = &self.lock().current {
                        leases.countdowns.retain_run(&current.router_run);
                    }
                    // Drop the awaited reservation only if `sync_registered` actually replaced or
                    // cleared its connection; early returns keep both `active` and `Awaiting(id)`.
                    if pending_reservation.as_ref().is_some_and(|(res_conn, _)| {
                        active.as_ref().map(|(id, _, _)| *id) != Some(*res_conn)
                    }) {
                        drop(pending_reservation.take());
                    }
                }
                (conn_id, arrived) = submission::wait_pending(&mut pending_reservation), if has_pending => {
                    drop(pending_reservation.take());
                    let (stale_held, callbacks) = {
                        let mut state = self.lock();
                        if matches!(state.waiting, WaitingPlaceSlot::Awaiting(id) if id == conn_id) {
                            state.waiting = WaitingPlaceSlot::Empty;
                        }
                        match arrived {
                            Some(place)
                                if state
                                    .current
                                    .as_ref()
                                    .is_some_and(|live| live.conn_id == conn_id) =>
                            {
                                let prev = state.held.replace(place);
                                (prev, Self::upgrade_callbacks(&state))
                            }
                            Some(place) => (Some(place), None),
                            // A reservation that ended with its connection resets cleanly.
                            None => (None, None),
                        }
                    };
                    drop(stale_held);
                    if let Some(callbacks) = callbacks {
                        callbacks.pump_due_calls_callback();
                        // Release an unused held place outside the lock without touching `waiting`.
                        let unused_held = self.lock().held.take();
                        drop(unused_held);
                    }
                }
                () = lease_timer, if active.is_some() => {
                    leases.expire_due(self);
                }
                Some(result) = leases.pending.next(), if !leases.pending.is_empty() => leases.settled(result),
                () = self.retry_changed.notified() => {}
                () = retry, if active.is_some() => self.notify_capacity_available(),
                incoming = mac_calls.next_call() => {
                    let Some(call) = incoming else {
                        drop(pending_reservation.take());
                        self.end_generation(&mut active, &mut last_enrollment, schedule_feeder.as_ref());
                        return;
                    };
                    if matches!(call.request.as_ref(), MacCall::ActivateApprovalLease(_) | MacCall::ClearApprovalLease(_)) {
                        leases.receive(self, call);
                    } else if matches!(call.request.as_ref(), MacCall::DeliverEnding(_)) {
                        self.handle_incoming_deliver_ending(call);
                    } else if matches!(call.request.as_ref(), MacCall::StartScheduleRun(_)) {
                        if let Some(feeder) = &schedule_feeder {
                            if let Err(refused) = feeder.forward(call) {
                                tracing::debug!(
                                    "refused StartScheduleRun because schedule feeder closed"
                                );
                                let _ = refused.answer.refuse(LinkCallRefusal::UnknownCall);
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
                let (conn_id, callbacks, stale_slots) = {
                    let mut state = self.lock();
                    let stale_slots = state.take_place_slots();
                    state.next_conn_id = state.next_conn_id.saturating_add(1);
                    let conn_id = state.next_conn_id;
                    if state.known_connections.len() >= MAX_KNOWN_CONNECTIONS {
                        state.known_connections.pop_front();
                    }
                    state.known_connections.push_back(KnownApprovalConnection {
                        physical: physical_conn.clone(),
                        conn_id,
                        enrollment: enrollment.clone(),
                        router_run: router_run.clone(),
                    });
                    state.current = Some(LiveApprovalConnection {
                        conn_id,
                        work_link,
                        router_run: router_run.clone(),
                        central_calls: central_calls.clone(),
                    });
                    (conn_id, Self::upgrade_callbacks(&state), stale_slots)
                };
                drop(stale_slots);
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
        let (callbacks, stale_slots) = {
            let mut state = self.lock();
            let stale_slots = if state
                .current
                .as_ref()
                .is_some_and(|live| live.conn_id == conn_id)
            {
                state.current = None;
                state.take_place_slots()
            } else {
                (None, None)
            };
            (Self::upgrade_callbacks(&state), stale_slots)
        };
        drop(stale_slots);
        if let Some(callbacks) = callbacks {
            callbacks.on_run_gate_event_callback(RunGateEvent::ConnectionLost {
                link: LinkAttempt {
                    connection: conn_id,
                    dial: DialAttempt::new(conn_id),
                },
            });
        }
    }

    fn notify_capacity_available(&self) {
        let callbacks = {
            let state = self.lock();
            state
                .current
                .as_ref()
                .and_then(|_| Self::upgrade_callbacks(&state))
        };
        if let Some(callbacks) = callbacks {
            callbacks.pump_due_calls_callback();
        }
    }

    fn end_generation(
        &self,
        active: &mut Option<(u64, WorkLinkEnrollment, ConnectionAttempt)>,
        last_enrollment: &mut Option<WorkLinkEnrollment>,
        schedule_feeder: Option<&MacCallFeeder>,
    ) {
        let prev = active.take();
        if let Some((_, _, ref prev_physical)) = prev
            && let Some(feeder) = schedule_feeder
        {
            feeder.close_connection(prev_physical);
        }
        let ended_enrollment = last_enrollment.take();
        let (callbacks, stale_slots) = {
            let mut state = self.lock();
            let stale_slots = state.take_place_slots();
            if let Some((prev_id, _, _)) = prev {
                if state
                    .current
                    .as_ref()
                    .is_some_and(|live| live.conn_id == prev_id)
                {
                    state.current = None;
                }
                state.known_connections.clear();
            }
            (
                ended_enrollment
                    .as_ref()
                    .and_then(|_| Self::upgrade_callbacks(&state)),
                stale_slots,
            )
        };
        drop(stale_slots);
        if let (Some(enrollment), Some(callbacks)) = (ended_enrollment, callbacks) {
            callbacks.on_run_gate_event_callback(RunGateEvent::AuthenticatedEnrollmentEnded {
                enrollment,
            });
        }
    }
}

#[path = "approval_lease_link.rs"]
mod lease_link;

#[path = "approval_link_submission.rs"]
mod submission;

#[cfg(test)]
#[path = "approval_link_test.rs"]
mod tests;
