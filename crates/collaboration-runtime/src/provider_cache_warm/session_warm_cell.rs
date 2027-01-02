//! Per-run policy, timer, and submit-fence state for the cache-warm worker.
use super::warm_ports::{WarmChangeScope, WarmRun, WarmSessionScope};
use provider_session_machines::{
    cache_warm_machine::CacheWarm,
    cache_warm_policy::{CacheWarmPolicyCell, PolicyWarmCadence},
};
use tokio_util::sync::CancellationToken;

pub(super) struct SessionWarmCell {
    pub(super) run: WarmRun,
    pub(super) standalone: CacheWarm,
    pub(super) managed: CacheWarmPolicyCell,
    pub(super) resolved_model: Option<super::WarmModelFence>,
    pub(super) ever_confirmed: bool,
    pub(super) scope: Option<WarmSessionScope>,
    #[cfg(test)]
    pub(super) timer_task: Option<tokio::task::Id>,
    pub(super) timer: Option<CancellationToken>,
    pub(super) resolve_cancel: Option<CancellationToken>,
    pub(super) history_requested: bool,
    next_attempt_id: u64,
    pub(super) active_submission: Option<(u64, CancellationToken)>,
}

impl SessionWarmCell {
    pub(super) fn new(run: WarmRun, fallback: Option<PolicyWarmCadence>) -> Self {
        Self {
            run,
            standalone: CacheWarm::Cold {
                last_real_end: None,
            },
            managed: CacheWarmPolicyCell::new(fallback),
            resolved_model: None,
            ever_confirmed: false,
            scope: None,
            #[cfg(test)]
            timer_task: None,
            timer: None,
            resolve_cancel: None,
            next_attempt_id: 0,
            history_requested: false,
            active_submission: None,
        }
    }

    pub(super) fn disarm(&mut self) {
        #[cfg(test)]
        {
            self.timer_task = None;
        }
        if let Some(timer) = self.timer.take() {
            timer.cancel();
        }
    }

    pub(super) fn cancel_resolve(&mut self) {
        if let Some(cancel) = self.resolve_cancel.take() {
            cancel.cancel();
        }
    }

    pub(super) fn cancel_submit_fence(&mut self) {
        if let Some((_, fence)) = self.active_submission.take() {
            fence.cancel();
        }
    }

    pub(super) fn begin_submission(
        &mut self,
        shutdown: &CancellationToken,
    ) -> (u64, CancellationToken) {
        self.cancel_submit_fence();
        self.next_attempt_id = self.next_attempt_id.wrapping_add(1);
        let attempt_id = self.next_attempt_id;
        let fence = shutdown.child_token();
        self.active_submission = Some((attempt_id, fence.clone()));
        (attempt_id, fence)
    }

    pub(super) fn matches_notice(&self, scope: &WarmChangeScope) -> bool {
        match &self.scope {
            Some(known) => known.matches_scope(scope),
            // Scope has not yet been confirmed by Central: invalidate conservatively so a
            // session-scoped disable during the first turn cannot be bypassed by compiled fallback.
            None => true,
        }
    }

    pub(super) fn reset(&mut self, run: WarmRun) {
        self.disarm();
        self.cancel_resolve();
        self.cancel_submit_fence();
        self.run = run;
        self.history_requested = false;
        self.resolved_model = None;
        self.ever_confirmed = false;
        self.scope = None;
        self.standalone = CacheWarm::Cold {
            last_real_end: None,
        };
        self.managed.reset();
    }
}
