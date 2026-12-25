use crate::wire_mapping;
use central_link_protocol::{
    harness_accounts_mac_rpc::HarnessMachineTarget, person_link_rpc::MachineHarnessSnapshotWire,
};
use router_clock::{ClockInstant, RuntimeClock};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};
use switchboard_account_contracts::AccountHarnessKind;
use tokio::sync::{Notify, watch};

#[derive(Default)]
pub(crate) struct SnapshotRetry {
    pub failures: u32,
    pub at: Option<ClockInstant>,
    pub parked: Option<watch::Receiver<()>>,
}
pub(crate) const CHECK_INTERVAL: Duration = Duration::from_secs(300);
const COALESCE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trigger {
    Registration,
    Change,
    Check,
    Retry,
}

/// The socket is temporary. Only a change of target invalidates its accepted rows.
#[derive(Default)]
pub(crate) struct Publisher {
    target: Option<HarnessMachineTarget>,
    accepted: BTreeMap<AccountHarnessKind, MachineHarnessSnapshotWire>,
    usage_after: BTreeMap<AccountHarnessKind, ClockInstant>,
    check: Option<ClockInstant>,
    pub(crate) checking: bool,
    change: Option<ClockInstant>,
    resets: BTreeMap<AccountHarnessKind, ClockInstant>,
    pub(crate) pending: BTreeMap<AccountHarnessKind, SnapshotRetry>,
    pub(crate) warned: BTreeSet<AccountHarnessKind>,
}

impl Publisher {
    pub(crate) fn register(&mut self, target: &HarnessMachineTarget, now: ClockInstant) {
        if self.target.is_none() || self.checking || self.resets.values().any(|at| *at <= now) {
            self.arm(now);
        }
        self.checking = false;
        if self.target.as_ref() != Some(target) {
            self.target = Some(target.clone());
            self.accepted.clear();
            self.usage_after.clear();
            self.resets.clear();
            self.pending.clear();
        }
        for retry in self.pending.values_mut() {
            *retry = SnapshotRetry::default();
        }
        self.change = None;
    }

    pub(crate) fn arm(&mut self, at: ClockInstant) {
        self.check = Some(self.check.map_or(at, |due| due.min(at)));
    }

    pub(crate) fn observe_reset(
        &mut self,
        kind: AccountHarnessKind,
        snapshot: &MachineHarnessSnapshotWire,
        clock: &dyn RuntimeClock,
    ) {
        self.resets.remove(&kind);
        let pool = &snapshot.exhaustion;
        if pool.usable_count == 0
            && pool.blocked_count > 0
            && let Some(reset) = pool.earliest_reset_at_ms
        {
            let left = reset.0.saturating_sub(clock.utc_now().timestamp_millis());
            if left > 0 {
                self.resets.insert(
                    kind,
                    clock.monotonic_now() + Duration::from_millis(left.unsigned_abs()),
                );
            }
        }
    }

    pub(crate) async fn next(&mut self, clock: &dyn RuntimeClock, wake: &Notify) -> Trigger {
        loop {
            let now = clock.monotonic_now();
            // A refresh may be waiting on provider I/O. Keep processing
            // events and retries, but never start a second refresh over it.
            let (check, reset) = if self.checking {
                (None, None)
            } else {
                (self.check, self.resets.values().copied().min())
            };
            let due = |at: Option<ClockInstant>| at.is_some_and(|at| at <= now);
            if due(check) || due(reset) {
                if due(check) {
                    self.check = None;
                }
                self.resets.retain(|_, at| *at > now);
                self.checking = true;
                return Trigger::Check;
            }
            if due(self.change) {
                self.change = None;
                return Trigger::Change;
            }
            let retry = self.pending.values().filter_map(|r| r.at).min();
            if due(retry) {
                return Trigger::Retry;
            }
            let mut activity = self
                .pending
                .values()
                .filter_map(|r| r.parked.as_ref())
                .next()
                .cloned();
            if self.pending.values().any(|r| {
                r.parked
                    .as_ref()
                    .is_some_and(|rx| rx.has_changed().unwrap_or(false))
            }) {
                for retry in self.pending.values_mut() {
                    if retry
                        .parked
                        .as_ref()
                        .is_some_and(|rx| rx.has_changed().unwrap_or(false))
                    {
                        *retry = SnapshotRetry {
                            at: Some(now),
                            ..Default::default()
                        };
                    }
                }
                continue;
            }
            let deadline = [check, reset, self.change, retry]
                .into_iter()
                .flatten()
                .min();
            tokio::select! {
                () = async {
                    if let Some(rx) = &mut activity && rx.changed().await.is_ok() {return;}
                    std::future::pending().await
                } => {}
                () = wake.notified() => {
                    for retry in self.pending.values_mut().filter(|retry|retry.parked.is_some()) {
                        *retry = SnapshotRetry::default();
                    }
                    let now = clock.monotonic_now();
                    self.change.get_or_insert(now + COALESCE);
                    self.arm(now + CHECK_INTERVAL);
                }
                () = async {
                    match deadline {
                        Some(at) => clock.sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => {}
            }
        }
    }

    pub(crate) fn should_publish(
        &mut self,
        kind: AccountHarnessKind,
        candidate: &MachineHarnessSnapshotWire,
        trigger: Trigger,
        now: ClockInstant,
    ) -> bool {
        let Some(old) = self.accepted.get(&kind) else {
            return true;
        };
        // Central may have applied an unanswered write. Reassert the current
        // value even if it has returned to the last acknowledged value.
        if self.pending.contains_key(&kind) || wire_mapping::state_changed(old, candidate) {
            return true;
        }
        if !wire_mapping::usage_changed(old, candidate) {
            return false;
        }
        // A reconnect must not pull a pending usage check forward.
        if matches!(trigger, Trigger::Change | Trigger::Retry)
            || (trigger == Trigger::Registration && self.check.is_some())
        {
            return false;
        }
        if let Some(&after) = self.usage_after.get(&kind)
            && now < after
        {
            self.arm(after);
            return false;
        }
        true
    }

    pub(crate) fn accept(
        &mut self,
        kind: AccountHarnessKind,
        candidate: MachineHarnessSnapshotWire,
        now: ClockInstant,
    ) {
        if self
            .accepted
            .get(&kind)
            .is_some_and(|previous| !wire_mapping::state_changed(previous, &candidate))
        {
            self.usage_after.insert(kind, now + CHECK_INTERVAL);
        }
        self.accepted.insert(kind, candidate);
        self.pending.remove(&kind);
    }
}
