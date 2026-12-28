//! The oracle tracks identities the nudge may cover. Rex receives only the nudge kind.
use hegel::generators as gs;
use router_clock::ClockInstant;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use switchboard_rex_delivery::domain::RexFallbackConfig;
use workspace_ids::ApprovalRequestId;

/// Record each outcome only after its generated case has passed the behavioral assertions.
pub(super) fn exercise(cases: u64, outcomes: &[&str], run: impl Fn(hegel::TestCase) -> usize) {
    let hits: Vec<_> = outcomes.iter().map(|_| AtomicUsize::new(0)).collect();
    hegel::Hegel::new(|case| {
        hits.get(run(case)).unwrap().fetch_add(1, Ordering::Relaxed);
    })
    .settings(hegel::Settings::new().test_cases(cases))
    .run();
    for (name, count) in outcomes.iter().zip(hits) {
        let count = count.into_inner();
        eprintln!("{name}: {count}");
        assert!(count > 0, "generated cases missed {name}");
    }
}

pub(super) fn draw_config(case: &hegel::TestCase) -> RexFallbackConfig {
    // Leave room for at least one strictly interior tick in both timing properties.
    RexFallbackConfig {
        enabled: true,
        cooldown_secs: case.draw(gs::integers::<u64>().min_value(2).max_value(120)),
        focused_quiet_window_secs: case.draw(gs::integers::<u64>().min_value(2).max_value(12)),
        skip_when_focused: case.draw(gs::booleans()),
        rex_binary_path: None,
    }
}

/// Generate a burst and a restart during cooldown before the unconstrained operations.
/// The same oracle observes both portions of the history.
pub(super) fn boundary_steps(
    case: &hegel::TestCase,
    window: Duration,
    cooldown: Duration,
) -> Vec<(u8, u16, u64)> {
    let mail = case.draw(gs::integers::<u8>().max_value(1));
    let first = case.draw(gs::integers::<u16>().min_value(1).max_value(6));
    let gap = case.draw(
        gs::integers::<u64>()
            .min_value(1)
            .max_value(window.as_secs() - 1),
    );
    let delay = case.draw(
        gs::integers::<u64>()
            .min_value(1)
            .max_value(cooldown.as_secs() - 1),
    );
    let mut steps = vec![
        (mail, first, 0),
        (2, 0, gap),
        (8, first, 0),
        (2, 0, window.as_secs() - gap),
        (2, 0, delay),
        (8, first + 1, 0),
        (11, 0, 0),
        (2, 0, cooldown.as_secs() - delay),
        (12, 0, 0),
    ];
    // After rebinding, use a background pane so a stale approval has no quiet gate
    // to hide behind. Re-offer both an observed id and an already delivered one.
    steps.extend([
        (4, 1, 0),
        (8, first, 0),
        (9, first + 1, 0),
        (8, first + 1, 0),
        (8, first, 0),
        (2, 0, cooldown.as_secs()),
        (4, 2, 0),
    ]);
    steps
}

#[derive(Default)]
pub(super) struct ApprovalHistory {
    pending_approvals: BTreeMap<ApprovalRequestId, ClockInstant>,
    known_approvals: BTreeSet<ApprovalRequestId>,
    observed_approvals: BTreeSet<ApprovalRequestId>,
}
impl ApprovalHistory {
    pub(super) fn enqueue(&mut self, id: ApprovalRequestId, now: ClockInstant) -> bool {
        if self.known_approvals.contains(&id) || self.observed_approvals.contains(&id) {
            return false;
        }
        let std::collections::btree_map::Entry::Vacant(entry) = self.pending_approvals.entry(id)
        else {
            return false;
        };
        entry.insert(now + Duration::from_secs(3600));
        true
    }
    pub(super) fn observe(&mut self, id: ApprovalRequestId) {
        self.pending_approvals.remove(&id);
        self.observed_approvals.insert(id);
    }
    /// A left-over line was typed for an earlier request, so it may name none that waits now.
    pub(super) fn record_delivery(&mut self, now: ClockInstant, left_over: bool) {
        self.pending_approvals.retain(|_, expires| *expires > now);
        assert!(
            left_over || !self.pending_approvals.is_empty(),
            "approval nudge without an unobserved, unnudged request"
        );
        for id in std::mem::take(&mut self.pending_approvals).into_keys() {
            assert!(!self.observed_approvals.contains(&id));
            assert!(self.known_approvals.insert(id), "repeat approval delivery");
        }
    }
}

#[derive(Default)]
pub(super) struct CampaignReach {
    focused_quiet: AtomicUsize,
    cooldown_suppressed: AtomicUsize,
    combined: AtomicUsize,
    invalidated_and_rebound: AtomicUsize,
    left_over_line: AtomicUsize,
    binding_kept: AtomicUsize,
    binding_kept_when_asked: AtomicUsize,
}
impl CampaignReach {
    pub(super) fn focused(&self) {
        self.focused_quiet.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn cooldown(&self) {
        self.cooldown_suppressed.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn combined(&self) {
        self.combined.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn rebound(&self) {
        self.invalidated_and_rebound.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn kept_over_restart(&self) {
        self.binding_kept.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn kept_when_asked_again(&self) {
        self.binding_kept_when_asked.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn left_over(&self) {
        self.left_over_line.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn assert_exercised(&self) {
        for (rule, counter) in [
            ("focused quiet delivery", &self.focused_quiet),
            ("cooldown suppression", &self.cooldown_suppressed),
            ("combined delivery", &self.combined),
            ("left-over line submitted", &self.left_over_line),
            ("binding kept over a Router restart", &self.binding_kept),
            (
                "binding kept when the chat asked again",
                &self.binding_kept_when_asked,
            ),
            (
                "restart invalidation and rebind",
                &self.invalidated_and_rebound,
            ),
        ] {
            let count = counter.load(Ordering::Relaxed);
            eprintln!("{rule}: {count}");
            assert!(count > 0, "generated histories missed {rule}");
        }
    }
}
