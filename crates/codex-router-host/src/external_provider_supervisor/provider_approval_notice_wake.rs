#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Wakes a sleeping managed parent session when every awake tier returned `NotHere` (T-0257).
//!
//! One wake task per sleeping session runs in the supervisor's `operation_tasks` and observes
//! `central_registration_stop`, so Host shutdown ends and drains it before the provider store
//! closes. The waking batch and `BusyNotices` share one `Mutex` so a notice moves from waking
//! to the live run's busy queue in one step with no gap and no duplicate wake.

use std::sync::Arc;

use collaboration_protocol::SessionRef;
use futures_util::future::BoxFuture;
use provider_session_machines::{
    MonotonicInstant,
    approval_notice_queue::{NoticeBatch, Retained},
    approval_notice_wake::{WakeAction, WakeKeep, WakeLoadEnd},
};
use router_clock::ClockInstant;
use switchboard_message_system::approval_notice_driver::{
    ApprovalNoticeDelivery, ApprovalNoticeDeliveryPort, ApprovalRequestId, CentralSessionId,
};
use tokio::sync::Notify;

use super::{ApprovalNoticeAdapter, ParentRun, RUN_RESOLUTION_ATTEMPTS};
#[cfg(any(test, feature = "test-support"))]
use super::{NoticeCredentials, NoticeDelivery, NoticeDeliveryPauses};
#[cfg(any(test, feature = "test-support"))]
use crate::approval_notice_book::NoticeBook;

#[cfg(any(test, feature = "test-support"))]
impl crate::external_provider_supervisor::HostSupervisor {
    pub(crate) fn approval_notice_delivery_port_with_wake_and_pauses(
        self: &Arc<Self>,
        credentials: NoticeCredentials,
        book: NoticeBook,
        wake: Option<Arc<dyn ApprovalNoticeWakePort>>,
        pauses: Option<Arc<dyn NoticeDeliveryPauses>>,
    ) -> Arc<dyn ManagedApprovalNoticePort> {
        Arc::new(ApprovalNoticeAdapter(Arc::new(NoticeDelivery {
            supervisor: self.clone(),
            credentials,
            book,
            state: std::sync::Mutex::default(),
            wake,
            pauses,
        })))
    }
}

/// Result of checking a session's local provider record and saved desired state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WakeSavedStateCheck {
    /// Local record exists and `authorize(SavedSessionCommand::Wake)` allows waking.
    Open,
    /// Saved state is closed or archived (`authorize(SavedSessionCommand::Wake)` refused).
    ClosedOrArchived,
    /// No local provider session record exists for this target.
    MissingRecord,
    /// Local store or registrar could not be read right now.
    Unreadable,
}

/// Outcome of one shared `ensure_provider_session_loaded(..., LoadPolicy::MayLoad)` attempt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WakeSessionLoad {
    Loaded,
    LiveElsewhere,
    GoneForGood(&'static str),
    FailedForNow,
}

/// Composition-root port supplying saved-state inspection, shared session loading, awake-tier
/// redelivery on `LiveElsewhere`, and fallback nudges on give-up, keeping the supervisor
/// acyclic with `provider_acp_session_loading` and `composite_approval_notice_delivery`.
pub(crate) trait ApprovalNoticeWakePort: Send + Sync {
    fn check_saved_state(&self, target: &SessionRef) -> BoxFuture<'static, WakeSavedStateCheck>;

    fn load_session(&self, target: &SessionRef) -> BoxFuture<'static, WakeSessionLoad>;

    fn offer_awake_tiers(
        &self,
        session: CentralSessionId,
        request_id: ApprovalRequestId,
    ) -> BoxFuture<'static, ApprovalNoticeDelivery>;

    fn enqueue_fallback(
        &self,
        session: CentralSessionId,
        request_ids: Vec<ApprovalRequestId>,
    ) -> BoxFuture<'static, ()>;
}

/// Managed notice adapter called by `CompositeApprovalNoticeDeliveryPort` in two steps:
/// first `deliver_notice` (live run only), then `wake_if_managed` once every awake tier
/// answered `NotHere`.
pub(crate) trait ManagedApprovalNoticePort: ApprovalNoticeDeliveryPort {
    fn wake_if_managed(
        &self,
        session: CentralSessionId,
        request_id: ApprovalRequestId,
    ) -> BoxFuture<'static, ApprovalNoticeDelivery>;
}

enum WakeKeepPlan {
    None,
    StartTask {
        attempt: u32,
        notify: Arc<Notify>,
    },
    NotifyExisting(Arc<Notify>),
    StartDrain {
        run: ParentRun,
        snapshots:
            tokio::sync::watch::Receiver<provider_session_machines::session_owner::SessionSnapshot>,
    },
}

enum HandoffOutcome {
    HandedOver,
    Action(WakeAction<ApprovalRequestId>),
}

impl ManagedApprovalNoticePort for ApprovalNoticeAdapter {
    fn wake_if_managed(
        &self,
        session: CentralSessionId,
        request_id: ApprovalRequestId,
    ) -> BoxFuture<'static, ApprovalNoticeDelivery> {
        let adapter = self.clone();
        Box::pin(async move { adapter.wake_if_managed_inner(session, request_id).await })
    }
}

impl ApprovalNoticeAdapter {
    async fn wake_if_managed_inner(
        &self,
        session: CentralSessionId,
        request_id: ApprovalRequestId,
    ) -> ApprovalNoticeDelivery {
        let Some(wake_port) = self.0.wake.clone() else {
            return ApprovalNoticeDelivery::NotHere;
        };
        let target = match self.local_session(&session).await {
            Ok(Some(target)) => target,
            Ok(None) => return ApprovalNoticeDelivery::NotHere,
            Err(()) => return ApprovalNoticeDelivery::Failed,
        };
        if self.is_stopping() {
            return ApprovalNoticeDelivery::Failed;
        }
        match wake_port.check_saved_state(&target).await {
            WakeSavedStateCheck::Open => {}
            WakeSavedStateCheck::MissingRecord | WakeSavedStateCheck::ClosedOrArchived => {
                return ApprovalNoticeDelivery::NotHere;
            }
            WakeSavedStateCheck::Unreadable => return ApprovalNoticeDelivery::Failed,
        }
        if self.is_stopping() {
            return ApprovalNoticeDelivery::Failed;
        }
        let now = self.now_monotonic();
        let plan = {
            let mut state = self.state();
            if !state.waking.is_active(&session)
                && let Some((run, snapshots)) = self.live_owner_run(&target)
                && !state.busy.has_later_run(&session, run)
            {
                if state.busy.holds(&session, run, &request_id) {
                    return ApprovalNoticeDelivery::Kept;
                }
                match state.busy.retain(&session, run, request_id.clone()) {
                    Retained::StartedQueue => WakeKeepPlan::StartDrain { run, snapshots },
                    Retained::Joined => return ApprovalNoticeDelivery::Kept,
                    Retained::Stale => {
                        let keep = state.waking.keep(&session, request_id, now);
                        plan_wake_keep(&mut state, &session, keep)
                    }
                }
            } else {
                let keep = state.waking.keep(&session, request_id, now);
                plan_wake_keep(&mut state, &session, keep)
            }
        };
        match plan {
            WakeKeepPlan::None => {}
            WakeKeepPlan::StartDrain { run, snapshots } => {
                self.spawn_drain_when_idle(session, target, run, snapshots);
            }
            WakeKeepPlan::NotifyExisting(notify) => {
                notify.notify_one();
            }
            WakeKeepPlan::StartTask { attempt, notify } => {
                if self.is_stopping() {
                    self.stop_wake(&session);
                    return ApprovalNoticeDelivery::Failed;
                }
                let adapter = self.clone();
                self.0
                    .supervisor
                    .services
                    .operation_tasks
                    .spawn(async move {
                        adapter.run_wake(session, target, attempt, notify).await;
                    });
            }
        }
        ApprovalNoticeDelivery::Kept
    }

    async fn run_wake(
        self,
        session: CentralSessionId,
        target: SessionRef,
        mut attempt: u32,
        notify: Arc<Notify>,
    ) {
        let stop = self.0.supervisor.services.central_registration_stop.clone();
        let Some(wake_port) = self.0.wake.clone() else {
            self.stop_wake(&session);
            return;
        };
        loop {
            if stop.is_cancelled() {
                self.stop_wake(&session);
                return;
            }
            #[cfg(any(test, feature = "test-support"))]
            if let Some(pauses) = &self.0.pauses {
                tokio::select! {
                    biased;
                    () = stop.cancelled() => {
                        self.stop_wake(&session);
                        return;
                    }
                    () = pauses.before_wake_load(&session, attempt) => {}
                }
            }
            // Step 1: check saved state right before the load (shared with scheduled runs).
            let saved = tokio::select! {
                biased;
                () = stop.cancelled() => {
                    self.stop_wake(&session);
                    return;
                }
                saved = wake_port.check_saved_state(&target) => saved,
            };
            let load_outcome = match saved {
                WakeSavedStateCheck::ClosedOrArchived => {
                    WakeSessionLoad::GoneForGood("closed_or_archived")
                }
                WakeSavedStateCheck::MissingRecord => {
                    WakeSessionLoad::GoneForGood("missing_record")
                }
                WakeSavedStateCheck::Unreadable => WakeSessionLoad::FailedForNow,
                WakeSavedStateCheck::Open => tokio::select! {
                    biased;
                    () = stop.cancelled() => {
                        self.stop_wake(&session);
                        return;
                    }
                    outcome = wake_port.load_session(&target) => outcome,
                },
            };
            if stop.is_cancelled() {
                self.stop_wake(&session);
                return;
            }
            let next_action = match load_outcome {
                WakeSessionLoad::Loaded => {
                    #[cfg(any(test, feature = "test-support"))]
                    if let Some(pauses) = &self.0.pauses {
                        tokio::select! {
                            biased;
                            () = stop.cancelled() => {
                                self.stop_wake(&session);
                                return;
                            }
                            () = pauses.before_wake_handoff(&session, attempt) => {}
                        }
                    }
                    if stop.is_cancelled() {
                        self.stop_wake(&session);
                        return;
                    }
                    let now = self.now_monotonic();
                    match self.hand_over_woken_batch(&session, &target, attempt, now) {
                        HandoffOutcome::HandedOver => return,
                        HandoffOutcome::Action(action) => action,
                    }
                }
                WakeSessionLoad::GoneForGood(reason) => {
                    let now = self.now_monotonic();
                    let action =
                        self.finish_wake_load(&session, attempt, WakeLoadEnd::GoneForGood, now);
                    if let WakeAction::GiveUp(batch) = action {
                        self.log_and_fallback_given_up(&wake_port, &session, &batch, reason)
                            .await;
                    }
                    return;
                }
                WakeSessionLoad::LiveElsewhere => {
                    let ids = self.state().waking.batch_ids(&session);
                    let mut settled = Vec::new();
                    for id in ids {
                        let answer = tokio::select! {
                            biased;
                            () = stop.cancelled() => {
                                self.stop_wake(&session);
                                return;
                            }
                            answer = wake_port.offer_awake_tiers(session.clone(), id.clone()) => {
                                answer
                            }
                        };
                        if matches!(
                            answer,
                            ApprovalNoticeDelivery::Received | ApprovalNoticeDelivery::NotKnown
                        ) {
                            settled.push(id);
                        }
                    }
                    if stop.is_cancelled() {
                        self.stop_wake(&session);
                        return;
                    }
                    let now = self.now_monotonic();
                    self.finish_wake_load(
                        &session,
                        attempt,
                        WakeLoadEnd::LiveElsewhere { settled },
                        now,
                    )
                }
                WakeSessionLoad::FailedForNow => {
                    let now = self.now_monotonic();
                    self.finish_wake_load(&session, attempt, WakeLoadEnd::FailedForNow, now)
                }
            };
            let mut current = next_action;
            loop {
                match current {
                    WakeAction::Load { attempt: next } => {
                        attempt = next;
                        break;
                    }
                    WakeAction::Wait { until, .. } => {
                        let clock = self.0.supervisor.clock();
                        let deadline = ClockInstant::ZERO.after(until.elapsed());
                        tokio::select! {
                            biased;
                            () = stop.cancelled() => {
                                self.stop_wake(&session);
                                return;
                            }
                            () = notify.notified() => {}
                            () = clock.sleep_until(deadline) => {}
                        }
                        if stop.is_cancelled() {
                            self.stop_wake(&session);
                            return;
                        }
                        let now = self.now_monotonic();
                        let mut state = self.state();
                        current = state.waking.on_time_reached(&session, now);
                        if !state.waking.is_active(&session) {
                            state.wake_notifiers.remove(&session);
                        }
                    }
                    WakeAction::Expired(batch) => {
                        self.log_expired_wake(&session, &batch);
                        return;
                    }
                    WakeAction::GiveUp(batch) => {
                        self.log_and_fallback_given_up(&wake_port, &session, &batch, "given_up")
                            .await;
                        return;
                    }
                    WakeAction::HandOver(_) | WakeAction::Done => return,
                }
            }
        }
    }

    fn hand_over_woken_batch(
        &self,
        session: &CentralSessionId,
        target: &SessionRef,
        attempt: u32,
        now: MonotonicInstant,
    ) -> HandoffOutcome {
        let mut start_drain = None;
        for _ in 0..RUN_RESOLUTION_ATTEMPTS {
            let live = self.live_owner_run(target);
            let mut state = self.state();
            let Some((run, snapshots)) = live else {
                let action =
                    state
                        .waking
                        .on_load_ended(session, attempt, WakeLoadEnd::FailedForNow, now);
                if !state.waking.is_active(session) {
                    state.wake_notifiers.remove(session);
                }
                return HandoffOutcome::Action(action);
            };
            if state.busy.has_later_run(session, run) {
                continue;
            }
            let WakeAction::HandOver(batch) =
                state
                    .waking
                    .on_load_ended(session, attempt, WakeLoadEnd::Loaded, now)
            else {
                if !state.waking.is_active(session) {
                    state.wake_notifiers.remove(session);
                }
                return HandoffOutcome::HandedOver;
            };
            state.wake_notifiers.remove(session);
            let retained = state.busy.retain_batch(session, run, batch);
            if retained == Retained::StartedQueue {
                start_drain = Some((run, snapshots));
            }
            drop(state);
            if let Some((run, snapshots)) = start_drain {
                self.spawn_drain_when_idle(session.clone(), target.clone(), run, snapshots);
            }
            return HandoffOutcome::HandedOver;
        }
        let action = self.finish_wake_load(session, attempt, WakeLoadEnd::FailedForNow, now);
        HandoffOutcome::Action(action)
    }

    fn finish_wake_load(
        &self,
        session: &CentralSessionId,
        attempt: u32,
        outcome: WakeLoadEnd<ApprovalRequestId>,
        now: MonotonicInstant,
    ) -> WakeAction<ApprovalRequestId> {
        let mut state = self.state();
        let action = state.waking.on_load_ended(session, attempt, outcome, now);
        if !state.waking.is_active(session) {
            state.wake_notifiers.remove(session);
        }
        action
    }

    fn stop_wake(&self, session: &CentralSessionId) {
        let mut state = self.state();
        let _ = state.waking.on_stopped(session);
        state.wake_notifiers.remove(session);
    }

    pub(super) fn is_stopping(&self) -> bool {
        self.0
            .supervisor
            .services
            .central_registration_stop
            .is_cancelled()
    }

    fn now_monotonic(&self) -> MonotonicInstant {
        MonotonicInstant::from_elapsed(
            self.0
                .supervisor
                .clock()
                .monotonic_now()
                .saturating_duration_since(ClockInstant::ZERO),
        )
    }

    async fn log_and_fallback_given_up(
        &self,
        wake_port: &Arc<dyn ApprovalNoticeWakePort>,
        session: &CentralSessionId,
        batch: &NoticeBatch<ApprovalRequestId>,
        reason: &'static str,
    ) {
        let ids = format_request_ids(batch);
        tracing::warn!(
            session = %session,
            reason,
            request_ids = %ids,
            overflowed = batch.overflowed(),
            "approval wake given up; unread requests remain pullable in Central"
        );
        wake_port
            .enqueue_fallback(session.clone(), batch.ids().to_vec())
            .await;
    }

    fn log_expired_wake(&self, session: &CentralSessionId, batch: &NoticeBatch<ApprovalRequestId>) {
        let ids = format_request_ids(batch);
        tracing::warn!(
            session = %session,
            request_ids = %ids,
            overflowed = batch.overflowed(),
            "approval wake stopped after one hour; approval window ended"
        );
    }
}

fn plan_wake_keep(
    state: &mut super::ApprovalNoticeState,
    session: &CentralSessionId,
    keep: WakeKeep,
) -> WakeKeepPlan {
    match keep {
        WakeKeep::StartWake { attempt } => {
            let notify = Arc::new(Notify::new());
            state
                .wake_notifiers
                .insert(session.clone(), Arc::clone(&notify));
            WakeKeepPlan::StartTask { attempt, notify }
        }
        WakeKeep::WakeNow { .. } => state
            .wake_notifiers
            .get(session)
            .cloned()
            .map_or(WakeKeepPlan::None, WakeKeepPlan::NotifyExisting),
        WakeKeep::JoinedLoading | WakeKeep::Duplicate => WakeKeepPlan::None,
    }
}

pub(super) fn format_request_ids(batch: &NoticeBatch<ApprovalRequestId>) -> String {
    batch
        .ids()
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
#[path = "provider_approval_notice_wake_test.rs"]
mod tests;
