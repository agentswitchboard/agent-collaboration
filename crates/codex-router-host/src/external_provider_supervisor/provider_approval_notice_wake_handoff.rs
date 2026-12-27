//! Handoff, clock, and logging helpers for sleeping-parent approval wakes (`T-0257`).

use std::sync::Arc;

use collaboration_protocol::SessionRef;
use provider_session_machines::{
    MonotonicInstant,
    approval_notice_queue::{NoticeBatch, Retained},
    approval_notice_wake::{
        WakeAction, WakeClockReading, WakeKeep, WakeKeepOutcome, WakeLoadEnd, WakeStep,
        WakeUtcMillis,
    },
};
use router_clock::ClockInstant;
use switchboard_message_system::approval_notice_driver::{ApprovalRequestId, CentralSessionId};
use tokio::sync::Notify;

use super::{
    ApprovalNoticeAdapter, ApprovalNoticeWakePort, HandoffOutcome, RUN_RESOLUTION_ATTEMPTS,
    WakeKeepPlan, WakeStartMode,
};

impl ApprovalNoticeAdapter {
    pub(super) fn hand_over_woken_batch(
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

    pub(super) fn finish_wake_load(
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

    pub(super) fn stop_wake(&self, session: &CentralSessionId) {
        let mut state = self.state();
        let _ = state.waking.on_stopped(session);
        state.wake_notifiers.remove(session);
    }

    pub(in super::super) fn is_stopping(&self) -> bool {
        self.0
            .supervisor
            .services
            .central_registration_stop
            .is_cancelled()
    }

    pub(super) fn now_clock_reading(&self) -> WakeClockReading {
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

    pub(super) async fn log_and_fallback_given_up(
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

    pub(super) fn log_expired_if_any(
        &self,
        session: &CentralSessionId,
        batch: Option<&NoticeBatch<ApprovalRequestId>>,
    ) {
        if let Some(batch) = batch {
            self.log_expired_wake(session, batch);
        }
    }

    pub(super) fn log_expired_wake(
        &self,
        session: &CentralSessionId,
        batch: &NoticeBatch<ApprovalRequestId>,
    ) {
        let ids = format_request_ids(batch);
        tracing::warn!(
            session = %session,
            request_ids = %ids,
            overflowed = batch.overflowed(),
            "approval wake stopped after one hour; approval window ended"
        );
    }
}

pub(super) fn keep_with_mode(
    state: &mut super::super::ApprovalNoticeState,
    session: &CentralSessionId,
    request_id: ApprovalRequestId,
    now: WakeClockReading,
    start_mode: WakeStartMode,
) -> WakeKeepOutcome<ApprovalRequestId> {
    match start_mode {
        WakeStartMode::LoadNow => state.waking.keep(session, request_id, now),
        WakeStartMode::WaitAfterTransientLookup => {
            state.waking.keep_deferred(session, request_id, now)
        }
    }
}

pub(super) fn plan_wake_keep(
    state: &mut super::super::ApprovalNoticeState,
    session: &CentralSessionId,
    keep: WakeKeep,
) -> WakeKeepPlan {
    match keep {
        WakeKeep::StartWake { attempt } => {
            let notify = Arc::new(Notify::new());
            state
                .wake_notifiers
                .insert(session.clone(), Arc::clone(&notify));
            WakeKeepPlan::StartTask {
                attempt,
                initial_wait: None,
                notify,
            }
        }
        WakeKeep::StartWakeWaiting { until, attempt } => {
            let notify = Arc::new(Notify::new());
            state
                .wake_notifiers
                .insert(session.clone(), Arc::clone(&notify));
            WakeKeepPlan::StartTask {
                attempt,
                initial_wait: Some(until),
                notify,
            }
        }
        WakeKeep::WakeNow { .. } => state
            .wake_notifiers
            .get(session)
            .cloned()
            .map_or(WakeKeepPlan::None, WakeKeepPlan::NotifyExisting),
        WakeKeep::JoinedLoading | WakeKeep::Duplicate => WakeKeepPlan::None,
    }
}

pub(in super::super) fn format_request_ids(batch: &NoticeBatch<ApprovalRequestId>) -> String {
    batch
        .ids()
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}
