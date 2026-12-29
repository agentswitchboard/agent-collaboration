//! One set of monotonic deadlines per running Router. Reconnects must not buy time.
use router_clock::ClockInstant;
use std::{collections::BTreeMap, time::Duration};
use workspace_ids::{ApprovalGrantLeaseId, RouterRunId};

#[derive(Default)]
pub struct ApprovalLeaseCountdowns {
    deadlines: BTreeMap<(ApprovalGrantLeaseId, RouterRunId), ClockInstant>,
}

impl ApprovalLeaseCountdowns {
    pub fn arm(
        &mut self,
        lease: ApprovalGrantLeaseId,
        run: RouterRunId,
        now: ClockInstant,
        remaining_ms: u64,
    ) -> bool {
        if !(1..=86_400_000).contains(&remaining_ms) {
            return false;
        }
        let Some(deadline) = now.checked_add(Duration::from_millis(remaining_ms)) else {
            return false;
        };
        let key = (lease, run);
        self.deadlines
            .entry(key)
            .and_modify(|prior| *prior = (*prior).min(deadline))
            .or_insert(deadline);
        true
    }

    pub fn clear(&mut self, lease: ApprovalGrantLeaseId, run: RouterRunId) {
        self.deadlines.remove(&(lease, run));
    }

    pub fn retain_run(&mut self, current: &RouterRunId) {
        self.deadlines.retain(|(_, run), _| run == current);
    }

    #[must_use]
    pub fn next_deadline(&self) -> Option<ClockInstant> {
        self.deadlines.values().copied().min()
    }

    pub fn take_due(&mut self, now: ClockInstant) -> Vec<(ApprovalGrantLeaseId, RouterRunId)> {
        let mut expired = Vec::new();
        self.deadlines.retain(|key, deadline| {
            if *deadline > now {
                return true;
            }
            expired.push(key.clone());
            false
        });
        expired
    }
}

#[cfg(test)]
#[path = "approval_lease_countdown_test.rs"]
mod tests;
