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
    approval_notice_wake::{
        WakeAction, WakeClockReading, WakeKeep, WakeLoadEnd, WakeStep, WakeUtcMillis,
    },
};
use router_clock::ClockInstant;
use switchboard_message_system::approval_notice_driver::{
    ApprovalNoticeDelivery, ApprovalRequestId, CentralSessionId,
};
use tokio::sync::Notify;

#[path = "provider_approval_notice_wake_ports.rs"]
mod ports;
pub(crate) use ports::{
    ApprovalNoticeWakePort, AwakeTierOfferOutcome, ManagedApprovalNoticePort, WakeSavedStateCheck,
    WakeSessionLoad,
};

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
    Step(WakeStep<ApprovalRequestId>),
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
        let now = self.now_clock_reading();
        let (plan, expired) = {
            let mut state = self.state();
            if !state.waking.is_active(&session)
                && let Some((run, snapshots)) = self.live_owner_run(&target)
                && !state.busy.has_later_run(&session, run)
            {
                if state.busy.holds(&session, run, &request_id) {
                    return ApprovalNoticeDelivery::Kept;
                }
                match state.busy.retain(&session, run, request_id.clone()) {
                    Retained::StartedQueue => (WakeKeepPlan::StartDrain { run, snapshots }, None),
                    Retained::Joined => return ApprovalNoticeDelivery::Kept,
                    Retained::Stale => {
                        let out = state.waking.keep(&session, request_id, now);
                        (plan_wake_keep(&mut state, &session, out.keep), out.expired)
                    }
                }
            } else {
                let out = state.waking.keep(&session, request_id, now);
                (plan_wake_keep(&mut state, &session, out.keep), out.expired)
            }
        };
        self.log_expired_if_any(&session, expired.as_ref());
        match plan {
            WakeKeepPlan::None => {}
            WakeKeepPlan::StartDrain { run, snapshots } => {
                self.spawn_drain_when_idle(session, target, run, snapshots);
            }
            WakeKeepPlan::NotifyExisting(notify) => notify.notify_one(),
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
                return self.stop_wake(&session);
            }
            #[cfg(any(test, feature = "test-support"))]
            if let Some(pauses) = &self.0.pauses
                && self
                    .stop_or(&stop, pauses.before_wake_load(&session, attempt))
                    .await
                    .is_none()
            {
                return self.stop_wake(&session);
            }
            // Prune any request whose own UTC hour elapsed before starting the program.
            if !self.prune_before_load_or_finish(&session, attempt) {
                return;
            }
            // Step 1: check saved state right before the load (shared with scheduled runs).
            let Some(saved) = self
                .stop_or(&stop, wake_port.check_saved_state(&target))
                .await
            else {
                return self.stop_wake(&session);
            };
            let load_outcome = match saved {
                WakeSavedStateCheck::ClosedOrArchived => {
                    WakeSessionLoad::GoneForGood("closed_or_archived")
                }
                WakeSavedStateCheck::MissingRecord => {
                    WakeSessionLoad::GoneForGood("missing_record")
                }
                WakeSavedStateCheck::Unreadable => WakeSessionLoad::FailedForNow,
                WakeSavedStateCheck::Open => {
                    let Some(outcome) = self.stop_or(&stop, wake_port.load_session(&target)).await
                    else {
                        return self.stop_wake(&session);
                    };
                    outcome
                }
            };
            if stop.is_cancelled() {
                return self.stop_wake(&session);
            }
            let mut current = match load_outcome {
                WakeSessionLoad::Loaded => {
                    #[cfg(any(test, feature = "test-support"))]
                    if let Some(pauses) = &self.0.pauses
                        && self
                            .stop_or(&stop, pauses.before_wake_handoff(&session, attempt))
                            .await
                            .is_none()
                    {
                        return self.stop_wake(&session);
                    }
                    if stop.is_cancelled() {
                        return self.stop_wake(&session);
                    }
                    let now = self.now_clock_reading();
                    match self.hand_over_woken_batch(&session, &target, attempt, now) {
                        HandoffOutcome::HandedOver => return,
                        HandoffOutcome::Step(step) => step,
                    }
                }
                WakeSessionLoad::GoneForGood(reason) => {
                    let step = self.finish_wake_load(
                        &session,
                        attempt,
                        WakeLoadEnd::GoneForGood,
                        self.now_clock_reading(),
                    );
                    self.log_expired_if_any(&session, step.expired.as_ref());
                    match step.action {
                        WakeAction::GiveUp(batch) => {
                            self.log_and_fallback_given_up(&wake_port, &session, &batch, reason)
                                .await;
                        }
                        WakeAction::Expired(batch) => self.log_expired_wake(&session, &batch),
                        WakeAction::Load { .. }
                        | WakeAction::Wait { .. }
                        | WakeAction::HandOver(_)
                        | WakeAction::Done => {}
                    }
                    return;
                }
                WakeSessionLoad::LiveElsewhere => {
                    let Some(step) = self
                        .handle_live_elsewhere(&stop, &wake_port, &session, attempt)
                        .await
                    else {
                        return self.stop_wake(&session);
                    };
                    step
                }
                WakeSessionLoad::FailedForNow => self.finish_wake_load(
                    &session,
                    attempt,
                    WakeLoadEnd::FailedForNow,
                    self.now_clock_reading(),
                ),
            };
            loop {
                self.log_expired_if_any(&session, current.expired.as_ref());
                match current.action {
                    WakeAction::Load { attempt: next } => {
                        attempt = next;
                        break;
                    }
                    WakeAction::Wait { until, .. } => {
                        let clock = self.0.supervisor.clock();
                        let deadline = ClockInstant::ZERO.after(until.elapsed());
                        tokio::select! {
                            biased;
                            () = stop.cancelled() => return self.stop_wake(&session),
                            () = notify.notified() => {}
                            () = clock.sleep_until(deadline) => {}
                        }
                        if stop.is_cancelled() {
                            return self.stop_wake(&session);
                        }
                        let now = self.now_clock_reading();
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
                        self.log_and_fallback_given_up(
                            &wake_port,
                            &session,
                            &batch,
                            "unwritable_terminal_fallback",
                        )
                        .await;
                        return;
                    }
                    WakeAction::HandOver(_) | WakeAction::Done => return,
                }
            }
        }
    }

    async fn stop_or<T>(
        &self,
        stop: &tokio_util::sync::CancellationToken,
        fut: impl std::future::Future<Output = T>,
    ) -> Option<T> {
        tokio::select! {
            biased;
            () = stop.cancelled() => None,
            value = fut => Some(value),
        }
    }

    fn prune_before_load_or_finish(&self, session: &CentralSessionId, attempt: u32) -> bool {
        let now_utc = self.now_clock_reading().utc;
        let step = {
            let mut state = self.state();
            let step = state.waking.prune_before_load(session, attempt, now_utc);
            if !state.waking.is_active(session) {
                state.wake_notifiers.remove(session);
            }
            step
        };
        self.log_expired_if_any(session, step.expired.as_ref());
        match step.action {
            WakeAction::Load { .. } => true,
            WakeAction::Expired(batch) => {
                self.log_expired_wake(session, &batch);
                false
            }
            WakeAction::Wait { .. }
            | WakeAction::HandOver(_)
            | WakeAction::GiveUp(_)
            | WakeAction::Done => false,
        }
    }

    async fn handle_live_elsewhere(
        &self,
        stop: &tokio_util::sync::CancellationToken,
        wake_port: &Arc<dyn ApprovalNoticeWakePort>,
        session: &CentralSessionId,
        attempt: u32,
    ) -> Option<WakeStep<ApprovalRequestId>> {
        let ids = self.state().waking.batch_ids(session);
        let mut settled = Vec::new();
        let mut give_up_remaining = false;
        for id in ids {
            let answer = self
                .stop_or(
                    stop,
                    wake_port.offer_awake_tiers(session.clone(), id.clone()),
                )
                .await?;
            match answer {
                AwakeTierOfferOutcome::Settled => settled.push(id),
                AwakeTierOfferOutcome::FallbackNudge => {
                    give_up_remaining = true;
                    break;
                }
                AwakeTierOfferOutcome::NotSettled => {}
            }
        }
        if stop.is_cancelled() {
            return None;
        }
        Some(self.finish_wake_load(
            session,
            attempt,
            WakeLoadEnd::LiveElsewhere {
                settled,
                give_up_remaining,
            },
            self.now_clock_reading(),
        ))
    }

    fn hand_over_woken_batch(
        &self,
        session: &CentralSessionId,
        target: &SessionRef,
        attempt: u32,
        now: WakeClockReading,
    ) -> HandoffOutcome {
        let mut start_drain = None;
        for _ in 0..RUN_RESOLUTION_ATTEMPTS {
            let live = self.live_owner_run(target);
            let mut state = self.state();
            let Some((run, snapshots)) = live else {
                let step =
                    state
                        .waking
                        .on_load_ended(session, attempt, WakeLoadEnd::FailedForNow, now);
                if !state.waking.is_active(session) {
                    state.wake_notifiers.remove(session);
                }
                return HandoffOutcome::Step(step);
            };
            if state.busy.has_later_run(session, run) {
                continue;
            }
            let step = state
                .waking
                .on_load_ended(session, attempt, WakeLoadEnd::Loaded, now);
            if !state.waking.is_active(session) {
                state.wake_notifiers.remove(session);
            }
            let expired = step.expired;
            let WakeAction::HandOver(batch) = step.action else {
                drop(state);
                self.log_expired_if_any(session, expired.as_ref());
                return HandoffOutcome::Step(WakeStep {
                    action: step.action,
                    expired: None,
                });
            };
            let retained = state.busy.retain_batch(session, run, batch);
            if retained == Retained::StartedQueue {
                start_drain = Some((run, snapshots));
            }
            drop(state);
            self.log_expired_if_any(session, expired.as_ref());
            if let Some((run, snapshots)) = start_drain {
                self.spawn_drain_when_idle(session.clone(), target.clone(), run, snapshots);
            }
            return HandoffOutcome::HandedOver;
        }
        HandoffOutcome::Step(self.finish_wake_load(
            session,
            attempt,
            WakeLoadEnd::FailedForNow,
            now,
        ))
    }

    fn finish_wake_load(
        &self,
        session: &CentralSessionId,
        attempt: u32,
        outcome: WakeLoadEnd<ApprovalRequestId>,
        now: WakeClockReading,
    ) -> WakeStep<ApprovalRequestId> {
        let mut state = self.state();
        let step = state.waking.on_load_ended(session, attempt, outcome, now);
        if !state.waking.is_active(session) {
            state.wake_notifiers.remove(session);
        }
        step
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

    fn now_clock_reading(&self) -> WakeClockReading {
        let clock = self.0.supervisor.clock();
        WakeClockReading {
            monotonic: MonotonicInstant::from_elapsed(
                clock
                    .monotonic_now()
                    .saturating_duration_since(ClockInstant::ZERO),
            ),
            utc: WakeUtcMillis::from_millis(clock.utc_now().timestamp_millis()),
        }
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

    fn log_expired_if_any(
        &self,
        session: &CentralSessionId,
        batch: Option<&NoticeBatch<ApprovalRequestId>>,
    ) {
        if let Some(batch) = batch {
            self.log_expired_wake(session, batch);
        }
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
