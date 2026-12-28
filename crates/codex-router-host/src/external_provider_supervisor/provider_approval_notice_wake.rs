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
    approval_notice_queue::Retained,
    approval_notice_wake::{WakeAction, WakeLoadEnd, WakeStep},
};
use router_clock::ClockInstant;
use switchboard_message_system::approval_notice_driver::{
    ApprovalNoticeDelivery, ApprovalRequestId, CentralSessionId,
};
use tokio::sync::Notify;

#[path = "provider_approval_notice_wake_handoff.rs"]
mod handoff;
#[path = "provider_approval_notice_wake_ports.rs"]
mod ports;

pub(super) use handoff::format_request_ids;
use handoff::{keep_with_mode, plan_wake_keep};
pub(crate) use ports::{
    ApprovalNoticeWakePort, AwakeTierOfferOutcome, ManagedApprovalNoticePort, TerminalPreLoadCheck,
    WakeSavedStateCheck, WakeSessionLoad, WakeStartMode,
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
        initial_wait: Option<MonotonicInstant>,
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
        start_mode: WakeStartMode,
    ) -> BoxFuture<'static, ApprovalNoticeDelivery> {
        let adapter = self.clone();
        Box::pin(async move {
            adapter
                .wake_if_managed_inner(session, request_id, start_mode)
                .await
        })
    }
}

impl ApprovalNoticeAdapter {
    async fn wake_if_managed_inner(
        &self,
        session: CentralSessionId,
        request_id: ApprovalRequestId,
        start_mode: WakeStartMode,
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
                        let out = keep_with_mode(&mut state, &session, request_id, now, start_mode);
                        (plan_wake_keep(&mut state, &session, out.keep), out.expired)
                    }
                }
            } else {
                let out = keep_with_mode(&mut state, &session, request_id, now, start_mode);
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
            WakeKeepPlan::StartTask {
                attempt,
                initial_wait,
                notify,
            } => {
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
                        adapter
                            .run_wake(session, target, attempt, initial_wait, notify)
                            .await;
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
        mut initial_wait: Option<MonotonicInstant>,
        notify: Arc<Notify>,
    ) {
        let stop = self.0.supervisor.services.central_registration_stop.clone();
        let Some(wake_port) = self.0.wake.clone() else {
            self.stop_wake(&session);
            return;
        };
        loop {
            if let Some(until) = initial_wait.take() {
                match self
                    .wait_until_next_attempt(&stop, &wake_port, &session, &notify, until)
                    .await
                {
                    Some(next) => attempt = next,
                    None => return,
                }
            }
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
            if !self.prune_before_load_or_finish(&session, attempt) {
                return;
            }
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
                    let Some(terminal) = self
                        .stop_or(&stop, wake_port.check_terminal_before_load(session.clone()))
                        .await
                    else {
                        return self.stop_wake(&session);
                    };
                    match terminal {
                        TerminalPreLoadCheck::Absent => {
                            let Some(outcome) =
                                self.stop_or(&stop, wake_port.load_session(&target)).await
                            else {
                                return self.stop_wake(&session);
                            };
                            outcome
                        }
                        TerminalPreLoadCheck::Unavailable => WakeSessionLoad::FailedForNow,
                        TerminalPreLoadCheck::LiveElsewhere => WakeSessionLoad::LiveElsewhere,
                    }
                }
            };
            if stop.is_cancelled() {
                return self.stop_wake(&session);
            }
            let current = match load_outcome {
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
            self.log_expired_if_any(&session, current.expired.as_ref());
            match current.action {
                WakeAction::Load { attempt: next } => attempt = next,
                WakeAction::Wait { until, .. } => {
                    #[cfg(any(test, feature = "test-support"))]
                    if let Some(pauses) = &self.0.pauses {
                        pauses.wake_retry_scheduled(&session);
                    }
                    match self
                        .wait_until_next_attempt(&stop, &wake_port, &session, &notify, until)
                        .await
                    {
                        Some(next) => attempt = next,
                        None => return,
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

    async fn wait_until_next_attempt(
        &self,
        stop: &tokio_util::sync::CancellationToken,
        wake_port: &Arc<dyn ApprovalNoticeWakePort>,
        session: &CentralSessionId,
        notify: &Arc<Notify>,
        mut until: MonotonicInstant,
    ) -> Option<u32> {
        loop {
            let clock = self.0.supervisor.clock();
            let deadline = ClockInstant::ZERO.after(until.elapsed());
            tokio::select! {
                biased;
                () = stop.cancelled() => {
                    self.stop_wake(session);
                    return None;
                }
                () = notify.notified() => {}
                () = clock.sleep_until(deadline) => {}
            }
            if stop.is_cancelled() {
                self.stop_wake(session);
                return None;
            }
            let now = self.now_clock_reading();
            let step = {
                let mut state = self.state();
                let step = state.waking.on_time_reached(session, now);
                if !state.waking.is_active(session) {
                    state.wake_notifiers.remove(session);
                }
                step
            };
            self.log_expired_if_any(session, step.expired.as_ref());
            match step.action {
                WakeAction::Load { attempt } => return Some(attempt),
                WakeAction::Wait {
                    until: next_until, ..
                } => until = next_until,
                WakeAction::Expired(batch) => {
                    self.log_expired_wake(session, &batch);
                    return None;
                }
                WakeAction::GiveUp(batch) => {
                    self.log_and_fallback_given_up(
                        wake_port,
                        session,
                        &batch,
                        "unwritable_terminal_fallback",
                    )
                    .await;
                    return None;
                }
                WakeAction::HandOver(_) | WakeAction::Done => return None,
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
}

#[cfg(test)]
#[path = "provider_approval_notice_wake_test.rs"]
mod tests;
