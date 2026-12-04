#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Pure Central prompt-cache keep-warm policy, cadence, epoch, coalescing, and
//! remote-refresh scheduling state machine.
//!
//! No I/O, no locks, no wall-clock reads: the Host adapter feeds events and
//! resolved policy observations on its one injected `RuntimeClock` and runs the
//! returned scheduling decisions.
use crate::MonotonicInstant;
use session_event_model::InputId;
use std::time::Duration;

/// How often an idle Central-managed session refreshes policy from Central so
/// cross-machine overrides (for example enabling Cursor or shortening Claude
/// cadence from another Mac) take effect without waiting for another turn.
pub const REMOTE_POLICY_POLL_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// Maximum idle duration during which a disabled Central-managed session polls
/// for remote overrides (matches the 168-hour maximum keep-warm window).
pub const MAX_REMOTE_POLL_WINDOW: Duration = Duration::from_secs(168 * 3600);

/// One enabled prompt-cache keep-warm cadence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PolicyWarmCadence {
    pub every: Duration,
    pub keep_warm_for: Duration,
}

/// Authoritative policy remembered for one session.
///
/// Distinct from `Option<PolicyWarmCadence>`:
/// - A confirmed `Disabled` decision is never undone by a transient Central outage (`None`).
/// - A `Stale` decision (set immediately when a local mutation is acknowledged or its reply
///   is lost) never falls back to a pre-mutation `Enabled` policy or compiled default; it
///   suppresses warming and retries on `PollPolicy` until Central confirms the new policy.
/// - Only `Unresolved` (no Central decision or local mutation yet) falls back to the
///   compiled/local fallback cadence.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ResolvedWarmPolicy {
    #[default]
    Unresolved,
    Stale,
    Disabled,
    Enabled(PolicyWarmCadence),
}

impl ResolvedWarmPolicy {
    /// Updates this policy with a fresh lookup outcome:
    /// - `Some(Some(cadence))` -> `Enabled(cadence)`
    /// - `Some(None)` -> `Disabled`
    /// - `None` (Central unreachable / unregistered) -> preserves `Stale`, `Disabled`,
    ///   `Enabled`, or `Unresolved`.
    pub fn record_lookup(&mut self, resolved: Option<Option<PolicyWarmCadence>>) {
        match resolved {
            Some(Some(cadence)) => *self = Self::Enabled(cadence),
            Some(None) => *self = Self::Disabled,
            None => {}
        }
    }

    /// Resolves the active cadence to enforce now.
    #[must_use]
    pub const fn effective_cadence(
        self,
        fallback: Option<PolicyWarmCadence>,
    ) -> Option<PolicyWarmCadence> {
        match self {
            Self::Enabled(cadence) => Some(cadence),
            Self::Disabled | Self::Stale => None,
            Self::Unresolved => fallback,
        }
    }
}

/// Why the Host's single per-session timer is armed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WarmTimerKind {
    /// The next warm prompt is due at this deadline; re-verify policy before submitting.
    FireWarm,
    /// Re-query Central policy at this deadline to detect remote cross-machine overrides.
    PollPolicy,
}

/// Pure per-session lifecycle phase for Central-managed prompt-cache warming.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ManagedWarmPhase {
    Cold {
        last_real_end: Option<MonotonicInstant>,
    },
    Busy {
        real: bool,
        last_real_end: Option<MonotonicInstant>,
        warm: Option<InputId>,
    },
    Armed {
        last_real_end: MonotonicInstant,
        deadline: MonotonicInstant,
        kind: WarmTimerKind,
    },
    Warming {
        input: InputId,
        last_real_end: MonotonicInstant,
    },
}

/// What the Host adapter must do after `apply_resolved_policy`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WarmScheduleDecision {
    IgnoreStale,
    Disarm,
    Arm {
        at: MonotonicInstant,
        kind: WarmTimerKind,
        epoch: u64,
    },
}

/// What the Host adapter must do when a `FireWarm` timer wakes and finishes its
/// pre-submit policy re-verification.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WarmFireDecision {
    IgnoreStale,
    Suppressed {
        next_poll: Option<(MonotonicInstant, u64)>,
    },
    Rearm {
        at: MonotonicInstant,
        kind: WarmTimerKind,
        epoch: u64,
    },
    SubmitWarm {
        input: InputId,
    },
}

/// Action returned when a local mutation requests a coalesced refresh for one session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RefreshRequestOutcome {
    /// Cancel any in-flight prompt submission fence before the provider owner accepts it.
    pub cancel_submit_fence: bool,
    /// Spawn a policy resolve task for this epoch if `Some`; `None` means either
    /// not eligible or coalesced behind an already in-flight resolve.
    pub spawn_resolve_epoch: Option<u64>,
}

/// Pure per-session policy, epoch, timer, and refresh-coalescing owner.
#[derive(Clone, Debug)]
pub struct CacheWarmPolicyCell {
    fallback: Option<PolicyWarmCadence>,
    phase: ManagedWarmPhase,
    policy: ResolvedWarmPolicy,
    last_turn_ended_at: Option<MonotonicInstant>,
    /// Warm prompt input IDs whose admission outcome is still pending. Retained across
    /// policy refreshes so an already-admitted warm prompt never gets reclassified as real work.
    pending_warm_inputs: Vec<InputId>,
    epoch: u64,
    in_flight_resolve: bool,
    pending_refresh: bool,
}

impl CacheWarmPolicyCell {
    #[must_use]
    pub const fn new(fallback: Option<PolicyWarmCadence>) -> Self {
        Self::with_initial_policy(fallback, ResolvedWarmPolicy::Unresolved)
    }

    #[must_use]
    pub const fn new_stale(fallback: Option<PolicyWarmCadence>) -> Self {
        Self::with_initial_policy(fallback, ResolvedWarmPolicy::Stale)
    }

    const fn with_initial_policy(
        fallback: Option<PolicyWarmCadence>,
        policy: ResolvedWarmPolicy,
    ) -> Self {
        Self {
            fallback,
            phase: ManagedWarmPhase::Cold {
                last_real_end: None,
            },
            policy,
            last_turn_ended_at: None,
            pending_warm_inputs: Vec::new(),
            epoch: 0,
            in_flight_resolve: false,
            pending_refresh: false,
        }
    }

    #[must_use]
    pub const fn phase(&self) -> &ManagedWarmPhase {
        &self.phase
    }

    #[must_use]
    pub const fn policy(&self) -> ResolvedWarmPolicy {
        self.policy
    }

    #[must_use]
    pub const fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn reset(&mut self) {
        self.reset_with_policy(ResolvedWarmPolicy::Unresolved);
    }

    pub fn reset_stale(&mut self) {
        self.reset_with_policy(ResolvedWarmPolicy::Stale);
    }

    fn reset_with_policy(&mut self, policy: ResolvedWarmPolicy) {
        self.phase = ManagedWarmPhase::Cold {
            last_real_end: None,
        };
        self.policy = policy;
        self.last_turn_ended_at = None;
        self.pending_warm_inputs.clear();
        self.epoch = self.epoch.wrapping_add(1);
        self.in_flight_resolve = false;
        self.pending_refresh = false;
    }

    /// A turn started; disarms timers and advances epoch so stale resolves drop.
    pub fn turn_started(&mut self, input: Option<InputId>) {
        self.epoch = self.epoch.wrapping_add(1);
        self.in_flight_resolve = false;
        self.pending_refresh = false;
        let last_real_end = self.last_real_end();
        let warm = match input {
            Some(started) => {
                let matched_pending = if let Some(pos) = self
                    .pending_warm_inputs
                    .iter()
                    .position(|pending| pending == &started)
                {
                    let _ = self.pending_warm_inputs.swap_remove(pos);
                    true
                } else {
                    false
                };
                let matched_warming = matches!(
                    &self.phase,
                    ManagedWarmPhase::Warming { input: warm, .. } if warm == &started
                );
                (matched_pending || matched_warming).then_some(started)
            }
            None => None,
        };
        let real = warm.is_none();
        self.phase = ManagedWarmPhase::Busy {
            real,
            last_real_end,
            warm,
        };
    }

    /// A steered real input joined a running warm turn, promoting it to real work.
    pub fn input_joined(&mut self, input: &InputId) {
        if let ManagedWarmPhase::Busy { real, warm, .. } = &mut self.phase
            && warm.as_ref() != Some(input)
        {
            *real = true;
            *warm = None;
        }
    }

    /// A turn ended. Returns `Some(epoch)` when the Host should spawn an async
    /// Central policy lookup (coalesced), or `None` if no real turn has completed.
    pub fn turn_ended(&mut self, at: MonotonicInstant) -> Option<u64> {
        let last_real_end = match &self.phase {
            ManagedWarmPhase::Busy {
                real,
                last_real_end,
                ..
            } => {
                if *real {
                    Some(at)
                } else {
                    *last_real_end
                }
            }
            ManagedWarmPhase::Cold { .. }
            | ManagedWarmPhase::Armed { .. }
            | ManagedWarmPhase::Warming { .. } => return None,
        };
        self.phase = ManagedWarmPhase::Cold { last_real_end };
        self.last_turn_ended_at = Some(at);
        self.epoch = self.epoch.wrapping_add(1);
        if last_real_end.is_none() {
            self.in_flight_resolve = false;
            self.pending_refresh = false;
            return None;
        }
        self.in_flight_resolve = true;
        self.pending_refresh = false;
        Some(self.epoch)
    }

    /// Requests a policy refresh for a matching session after an acknowledged (or
    /// reply-lost) local mutation.
    ///
    /// Always invalidates any cached policy to `ResolvedWarmPolicy::Stale` immediately
    /// across every phase (including `Busy`) so a subsequent Central disconnect can never
    /// warm on stale pre-mutation policy. Coalesces rapid refreshes to one in-flight lookup.
    pub fn request_policy_refresh(&mut self) -> RefreshRequestOutcome {
        self.policy = ResolvedWarmPolicy::Stale;
        match &self.phase {
            ManagedWarmPhase::Warming { last_real_end, .. } => {
                let last_real_end = *last_real_end;
                self.phase = ManagedWarmPhase::Cold {
                    last_real_end: Some(last_real_end),
                };
                self.epoch = self.epoch.wrapping_add(1);
                let spawn = if self.in_flight_resolve {
                    self.pending_refresh = true;
                    None
                } else {
                    self.in_flight_resolve = true;
                    self.pending_refresh = false;
                    Some(self.epoch)
                };
                RefreshRequestOutcome {
                    cancel_submit_fence: true,
                    spawn_resolve_epoch: spawn,
                }
            }
            ManagedWarmPhase::Cold {
                last_real_end: Some(last_real_end),
            }
            | ManagedWarmPhase::Armed { last_real_end, .. }
                if self.last_turn_ended_at.is_some() =>
            {
                let last_real_end = *last_real_end;
                self.phase = ManagedWarmPhase::Cold {
                    last_real_end: Some(last_real_end),
                };
                self.epoch = self.epoch.wrapping_add(1);
                let spawn = if self.in_flight_resolve {
                    self.pending_refresh = true;
                    None
                } else {
                    self.in_flight_resolve = true;
                    self.pending_refresh = false;
                    Some(self.epoch)
                };
                RefreshRequestOutcome {
                    cancel_submit_fence: false,
                    spawn_resolve_epoch: spawn,
                }
            }
            ManagedWarmPhase::Cold { .. }
            | ManagedWarmPhase::Busy { .. }
            | ManagedWarmPhase::Armed { .. } => RefreshRequestOutcome {
                cancel_submit_fence: false,
                spawn_resolve_epoch: None,
            },
        }
    }

    /// Applies a completed Central policy lookup and decides the next timer wake.
    /// Returns `(decision, follow_up_epoch)` where `follow_up_epoch` is `Some` when a
    /// coalesced refresh arrived while this lookup was in flight.
    pub fn apply_resolved_policy(
        &mut self,
        epoch: u64,
        now: MonotonicInstant,
        resolved: Option<Option<PolicyWarmCadence>>,
        enable_remote_poll: bool,
    ) -> (WarmScheduleDecision, Option<u64>) {
        self.in_flight_resolve = false;
        let follow_up = if self.pending_refresh && self.is_refreshable() {
            self.pending_refresh = false;
            self.in_flight_resolve = true;
            self.epoch = self.epoch.wrapping_add(1);
            Some(self.epoch)
        } else {
            self.pending_refresh = false;
            None
        };
        if self.epoch != epoch && follow_up.is_none() {
            return (WarmScheduleDecision::IgnoreStale, None);
        }
        if follow_up.is_some() {
            return (WarmScheduleDecision::Disarm, follow_up);
        }
        let (Some(last_real_end), Some(ended_at)) =
            (self.idle_last_real_end(), self.last_turn_ended_at)
        else {
            return (WarmScheduleDecision::IgnoreStale, None);
        };
        self.policy.record_lookup(resolved);
        let decision = self.schedule_from_policy(now, ended_at, last_real_end, enable_remote_poll);
        (decision, None)
    }

    /// Evaluates a `FireWarm` timer wake after re-verifying policy from Central.
    pub fn evaluate_fire_timer(
        &mut self,
        epoch: u64,
        now: MonotonicInstant,
        resolved: Option<Option<PolicyWarmCadence>>,
        input: InputId,
        enable_remote_poll: bool,
    ) -> WarmFireDecision {
        if self.epoch != epoch {
            return WarmFireDecision::IgnoreStale;
        }
        let (
            ManagedWarmPhase::Armed {
                last_real_end,
                kind: WarmTimerKind::FireWarm,
                ..
            },
            Some(ended_at),
        ) = (&self.phase, self.last_turn_ended_at)
        else {
            return WarmFireDecision::IgnoreStale;
        };
        let last_real_end = *last_real_end;
        self.policy.record_lookup(resolved);
        let Some(cadence) = self.policy.effective_cadence(self.fallback) else {
            self.phase = ManagedWarmPhase::Cold {
                last_real_end: Some(last_real_end),
            };
            let next_poll = self.schedule_remote_poll(now, last_real_end, enable_remote_poll);
            return WarmFireDecision::Suppressed { next_poll };
        };
        if now.saturating_duration_since(last_real_end) >= cadence.keep_warm_for {
            self.phase = ManagedWarmPhase::Cold {
                last_real_end: Some(last_real_end),
            };
            let next_poll = self.schedule_remote_poll(now, last_real_end, enable_remote_poll);
            return WarmFireDecision::Suppressed { next_poll };
        }
        let next_allowed = ended_at.after(cadence.every);
        if now.elapsed() < next_allowed.elapsed() {
            let (deadline, kind) = capped_deadline(now, next_allowed, enable_remote_poll);
            self.phase = ManagedWarmPhase::Armed {
                last_real_end,
                deadline,
                kind,
            };
            return WarmFireDecision::Rearm {
                at: deadline,
                kind,
                epoch: self.epoch,
            };
        }
        self.pending_warm_inputs.push(input.clone());
        self.phase = ManagedWarmPhase::Warming {
            input: input.clone(),
            last_real_end,
        };
        WarmFireDecision::SubmitWarm { input }
    }

    /// Evaluates a `PollPolicy` timer wake after re-querying Central policy.
    pub fn evaluate_poll_timer(
        &mut self,
        epoch: u64,
        now: MonotonicInstant,
        resolved: Option<Option<PolicyWarmCadence>>,
        enable_remote_poll: bool,
    ) -> WarmScheduleDecision {
        if self.epoch != epoch {
            return WarmScheduleDecision::IgnoreStale;
        }
        let (
            ManagedWarmPhase::Armed {
                last_real_end,
                kind: WarmTimerKind::PollPolicy,
                ..
            },
            Some(ended_at),
        ) = (&self.phase, self.last_turn_ended_at)
        else {
            return WarmScheduleDecision::IgnoreStale;
        };
        let last_real_end = *last_real_end;
        self.policy.record_lookup(resolved);
        self.schedule_from_policy(now, ended_at, last_real_end, enable_remote_poll)
    }

    /// Clears a warm prompt input ID once its submission is confirmed refused or fenced.
    pub fn forget_pending_warm_input(&mut self, input: &InputId) {
        self.pending_warm_inputs.retain(|pending| pending != input);
    }

    /// Warm prompt submission was refused or fenced; returns to `Cold` without retry.
    pub fn warm_refused(&mut self, input: &InputId) {
        self.forget_pending_warm_input(input);
        if let ManagedWarmPhase::Warming { last_real_end, .. } = self.phase {
            self.phase = ManagedWarmPhase::Cold {
                last_real_end: Some(last_real_end),
            };
        }
    }

    /// Session closed or unloaded; clears state and invalidates any in-flight tasks.
    pub fn session_gone(&mut self) {
        self.reset();
    }

    fn schedule_from_policy(
        &mut self,
        now: MonotonicInstant,
        ended_at: MonotonicInstant,
        last_real_end: MonotonicInstant,
        enable_remote_poll: bool,
    ) -> WarmScheduleDecision {
        if let Some(cadence) = self.policy.effective_cadence(self.fallback)
            && now.saturating_duration_since(last_real_end) < cadence.keep_warm_for
        {
            let target_fire = ended_at.after(cadence.every);
            let due_at = if target_fire.elapsed() < now.elapsed() {
                now
            } else {
                target_fire
            };
            let (deadline, kind) = capped_deadline(now, due_at, enable_remote_poll);
            self.phase = ManagedWarmPhase::Armed {
                last_real_end,
                deadline,
                kind,
            };
            return WarmScheduleDecision::Arm {
                at: deadline,
                kind,
                epoch: self.epoch,
            };
        }
        if let Some((poll_at, epoch)) =
            self.schedule_remote_poll(now, last_real_end, enable_remote_poll)
        {
            return WarmScheduleDecision::Arm {
                at: poll_at,
                kind: WarmTimerKind::PollPolicy,
                epoch,
            };
        }
        self.phase = ManagedWarmPhase::Cold {
            last_real_end: Some(last_real_end),
        };
        WarmScheduleDecision::Disarm
    }

    fn schedule_remote_poll(
        &mut self,
        now: MonotonicInstant,
        last_real_end: MonotonicInstant,
        enable_remote_poll: bool,
    ) -> Option<(MonotonicInstant, u64)> {
        if !enable_remote_poll
            || now.saturating_duration_since(last_real_end) >= MAX_REMOTE_POLL_WINDOW
        {
            return None;
        }
        let poll_at = now.after(REMOTE_POLICY_POLL_INTERVAL);
        self.phase = ManagedWarmPhase::Armed {
            last_real_end,
            deadline: poll_at,
            kind: WarmTimerKind::PollPolicy,
        };
        Some((poll_at, self.epoch))
    }

    fn is_refreshable(&self) -> bool {
        self.last_turn_ended_at.is_some()
            && matches!(
                self.phase,
                ManagedWarmPhase::Cold {
                    last_real_end: Some(_),
                } | ManagedWarmPhase::Armed { .. }
            )
    }

    fn idle_last_real_end(&self) -> Option<MonotonicInstant> {
        match self.phase {
            ManagedWarmPhase::Cold { last_real_end } => last_real_end,
            ManagedWarmPhase::Armed { last_real_end, .. } => Some(last_real_end),
            ManagedWarmPhase::Busy { .. } | ManagedWarmPhase::Warming { .. } => None,
        }
    }

    fn last_real_end(&self) -> Option<MonotonicInstant> {
        match self.phase {
            ManagedWarmPhase::Cold { last_real_end }
            | ManagedWarmPhase::Busy { last_real_end, .. } => last_real_end,
            ManagedWarmPhase::Armed { last_real_end, .. }
            | ManagedWarmPhase::Warming { last_real_end, .. } => Some(last_real_end),
        }
    }
}

fn capped_deadline(
    now: MonotonicInstant,
    fire_at: MonotonicInstant,
    enable_remote_poll: bool,
) -> (MonotonicInstant, WarmTimerKind) {
    if enable_remote_poll {
        let next_poll = now.after(REMOTE_POLICY_POLL_INTERVAL);
        if fire_at.elapsed() > next_poll.elapsed() {
            return (next_poll, WarmTimerKind::PollPolicy);
        }
    }
    (fire_at, WarmTimerKind::FireWarm)
}

#[cfg(test)]
#[path = "cache_warm_policy_test.rs"]
mod tests;
