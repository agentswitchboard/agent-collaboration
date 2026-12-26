//! Refusals arriving one after another, merged by the real controller and judged by
//! real selection: every dated cause ends at its own reset, the last one frees the
//! profile, and an undated refusal ends only with a full healthy read.
use super::*;
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use std::time::Duration;
use switchboard_account_contracts::{BucketQuotaHealth, RateLimitReachedType as Limit};

/// What a Claude worker reports for a used-up window, with its reset if named.
fn windowed(minutes: u32, at: impl Into<Option<i64>>) -> ProfileQuotaHealth {
    ProfileQuotaHealth {
        ordinary_usage_allowed: Some(false),
        spend_control_reached: Some(false),
        rate_limit_reached_type: Some(if minutes == 300 {
            Limit::ShortWindow
        } else {
            Limit::WeeklyWindow
        }),
        windows: vec![QuotaWindow::from_minutes(minutes, 100, at.into()).unwrap()],
        ..Default::default()
    }
}
/// An account-wide or overage refusal without a window.
fn windowless(overage: bool, at: Option<i64>) -> ProfileQuotaHealth {
    ProfileQuotaHealth {
        ordinary_usage_allowed: Some(false),
        spend_control_reached: Some(overage),
        rate_limit_reached_type: Some(if overage {
            Limit::SpendLimit
        } else {
            Limit::AccountQuota
        }),
        reset_at_ms: at,
        ..Default::default()
    }
}
/// Claude's weekly limits of its two model families.
const OPUS: &str = "seven_day_opus";
const SONNET: &str = "seven_day_sonnet";

/// A used-up limit of one model family, with its reset if named.
fn model_limit(limit: &str, at: impl Into<Option<i64>>) -> ProfileQuotaHealth {
    let bucket = BucketQuotaHealth::new(limit.into(), Some(100), Some(0), at.into()).unwrap();
    ProfileQuotaHealth {
        buckets: BTreeMap::from([(limit.to_owned(), bucket)]),
        ..Default::default()
    }
}
fn healthy() -> ProfileQuotaHealth {
    ProfileQuotaHealth {
        ordinary_usage_allowed: Some(true),
        spend_control_reached: Some(false),
        windows: [300, 10_080]
            .map(|minutes| QuotaWindow::from_minutes(minutes, 1, None).unwrap())
            .to_vec(),
        buckets: BTreeMap::from([OPUS, SONNET].map(|limit| {
            let bucket = BucketQuotaHealth::new(limit.into(), Some(1), Some(99), None).unwrap();
            (limit.to_owned(), bucket)
        })),
        ..Default::default()
    }
}

struct History {
    ctrl: AccountController<Ports, Ports, Ports, SixthHarness>,
    clock: Arc<ManualClock>,
    person: PersonId,
    scope: ExhaustionScope,
    id: Id,
}
impl History {
    async fn new() -> Self {
        let ports = Ports::default();
        let (person, scope) = scope(1);
        let id = add(&ports, &scope, 3).await;
        // Only the explicit full-read steps in these histories supply telemetry.
        ports
            .0
            .probe_errors
            .lock()
            .unwrap()
            .insert(id, Error::NotSupported);
        let clock = clock();
        Self {
            ctrl: controller_at(&ports, 1, clock.clone()),
            clock,
            person,
            scope,
            id,
        }
    }
    fn now(&self) -> i64 {
        use router_clock::RuntimeClock;
        self.clock.utc_now().timestamp_millis()
    }
    fn advance_to(&self, at: i64) {
        let by = u64::try_from(at - self.now()).unwrap();
        self.clock.advance(Duration::from_millis(by)).unwrap();
    }
    async fn observe(&self, quota: ProfileQuotaHealth, kind: Kind) {
        let quota = ProfileQuotaHealth {
            observed_at_ms: self.now(),
            ..quota
        };
        let request = personal_pool(&self.person, &self.scope);
        self.ctrl
            .observe_quota(&request, self.id, quota, kind, true)
            .await
            .unwrap();
    }
    async fn admits(&self, limit_id: Option<&str>) -> bool {
        let request = PoolRequest {
            limit_id,
            ..personal_pool(&self.person, &self.scope)
        };
        self.ctrl.select_for_new_session(&request).await.is_ok()
    }
}

#[tokio::test]
async fn a_windowless_refusal_after_an_expired_window_ends_at_its_own_deadline() {
    for overage in [false, true] {
        let h = History::new().await;
        h.observe(windowed(300, 1_000), Kind::SparseIncremental)
            .await;
        h.advance_to(1_500);
        assert!(h.admits(None).await);
        h.observe(windowless(overage, Some(5_000)), Kind::SparseIncremental)
            .await;
        h.advance_to(4_999);
        assert!(!h.admits(None).await);
        for at in [5_000, 5_001] {
            h.advance_to(at);
            assert!(h.admits(None).await, "at {at}");
        }
    }
}

#[tokio::test]
async fn overlapping_dated_refusals_end_with_the_later_one_in_either_order() {
    for (window_at, deadline) in [(3_000, 6_000), (6_000, 3_000)] {
        for (overage, window_first) in [(false, true), (false, false), (true, true), (true, false)]
        {
            let h = History::new().await;
            let mut reports = [
                windowed(300, window_at),
                windowless(overage, Some(deadline)),
            ];
            if !window_first {
                reports.reverse();
            }
            for report in reports {
                h.observe(report, Kind::SparseIncremental).await;
            }
            h.advance_to(5_999);
            assert!(
                !h.admits(None).await,
                "{window_at} {deadline} {window_first}"
            );
            h.advance_to(6_000);
            assert!(
                h.admits(None).await,
                "{window_at} {deadline} {window_first}"
            );
        }
    }
}

#[tokio::test]
async fn an_undated_refusal_outlasts_every_dated_one_until_a_full_healthy_read() {
    for dated in [windowed(300, 1_000), windowless(false, Some(1_000))] {
        for undated_first in [true, false] {
            let h = History::new().await;
            let mut reports = [windowless(false, None), dated.clone()];
            if !undated_first {
                reports.reverse();
            }
            for report in reports {
                h.observe(report, Kind::SparseIncremental).await;
            }
            h.advance_to(1_000_000);
            assert!(!h.admits(None).await);
            // A usage hint is not a full read.
            h.observe(healthy(), Kind::SparseIncremental).await;
            assert!(!h.admits(None).await);
            h.observe(healthy(), Kind::AuthoritativeFull).await;
            assert!(h.admits(None).await);
        }
    }
}

/// A five-hour rejection that names no reset, then the same rejection naming one:
/// the first is not explained by the second, so only a full healthy read ends it.
#[tokio::test]
async fn a_window_refused_without_a_reset_is_not_dated_by_a_later_report() {
    let h = History::new().await;
    h.observe(windowed(300, None), Kind::SparseIncremental)
        .await;
    h.observe(windowed(300, 60_000), Kind::SparseIncremental)
        .await;
    for at in [59_999, 60_000, 60_001] {
        h.advance_to(at);
        assert!(!h.admits(None).await, "at {at}");
    }
    h.observe(healthy(), Kind::SparseIncremental).await;
    assert!(!h.admits(None).await);
    h.observe(healthy(), Kind::AuthoritativeFull).await;
    assert!(h.admits(None).await);
}

/// The same for either model family's own limit, which never holds the other back.
#[tokio::test]
async fn a_model_refused_without_a_reset_is_not_dated_by_a_later_report() {
    for (refused, other) in [(OPUS, SONNET), (SONNET, OPUS)] {
        let h = History::new().await;
        h.observe(model_limit(refused, None), Kind::SparseIncremental)
            .await;
        h.observe(model_limit(refused, 60_000), Kind::SparseIncremental)
            .await;
        for at in [59_999, 60_000, 60_001] {
            h.advance_to(at);
            assert!(!h.admits(Some(refused)).await, "{refused} at {at}");
            assert!(h.admits(Some(other)).await, "{other} at {at}");
        }
        h.observe(healthy(), Kind::SparseIncremental).await;
        assert!(!h.admits(Some(refused)).await, "{refused}");
        assert!(h.admits(Some(other)).await, "{other}");
        h.observe(healthy(), Kind::AuthoritativeFull).await;
        assert!(h.admits(Some(refused)).await, "{refused}");
        assert!(h.admits(Some(other)).await, "{other}");

        // Named both times, the reset ends the refusal.
        let h = History::new().await;
        for at in [10_000, 60_000] {
            h.observe(model_limit(refused, at), Kind::SparseIncremental)
                .await;
        }
        h.advance_to(59_999);
        assert!(!h.admits(Some(refused)).await, "{refused}");
        h.advance_to(60_000);
        assert!(h.admits(Some(refused)).await, "{refused}");
    }
}

/// Each cause on its own: the resets of the two windows, the account's deadline,
/// one model family's reset, and whether an undated refusal stands.
#[derive(Default, Debug)]
struct Oracle {
    windows: [Option<i64>; 2],
    account: Option<i64>,
    model: Option<i64>,
    /// The model refused without a reset, and dated again afterwards.
    undated_model: bool,
    redated_model: bool,
    undated: bool,
    /// Windows refused without a reset, and those dated again afterwards.
    undated_windows: [bool; 2],
    redated_windows: [bool; 2],
}
impl Oracle {
    fn account_end(&self) -> Option<i64> {
        self.windows
            .into_iter()
            .chain([self.account])
            .max()
            .flatten()
    }
    fn blocks(&self, now: i64) -> bool {
        self.undated
            || self.undated_windows.contains(&true)
            || self.account_end().is_some_and(|end| now < end)
    }
}

#[test]
fn refusal_histories_end_exactly_when_their_last_cause_does() {
    let mut reach = ReachTracker::new(&[
        "window",
        "deadline",
        "undated",
        "model",
        "hint keeps the block",
        "full read clears",
        "blocked before the last end",
        "open at the last end",
        "window and deadline together",
        "undated outlasts dated",
        "undated window",
        "undated window outlasts its own later reset",
        "model blocked alone",
        "undated model",
        "model open at its reset",
        "undated model bucket outlasts its own later reset",
    ]);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    hegel::Hegel::new(|case| runtime.block_on(history(&case, &mut reach)))
        .settings(hegel::Settings::new().test_cases(600))
        .run();
    eprintln!("refusal histories: {reach:?}");
    reach.assert_all_reached();
}

async fn history(case: &hegel::TestCase, reach: &mut ReachTracker) {
    let h = History::new().await;
    let mut oracle = Oracle::default();
    // An account-wide refusal hides the model's own, so some histories have none.
    let model_only = case.draw(gs::integers::<u8>().max_value(2)) == 0;
    for _ in 0..case.draw(gs::integers::<u8>().min_value(2).max_value(10)) {
        let ahead =
            |case: &hegel::TestCase| case.draw(gs::integers::<i64>().min_value(1).max_value(5_000));
        let now = h.now();
        let mut event = None;
        let kind = if model_only {
            // The model's limit, dated or not, a usage hint, or time passing.
            [5, 5, 10, 6, 8][usize::from(case.draw(gs::integers::<u8>().max_value(4)))]
        } else {
            case.draw(gs::integers::<u8>().max_value(10))
        };
        match kind {
            0 | 1 => {
                let weekly = case.draw(gs::booleans());
                let at = now + ahead(case);
                h.observe(
                    windowed(if weekly { 10_080 } else { 300 }, at),
                    Kind::SparseIncremental,
                )
                .await;
                let window = usize::from(weekly);
                oracle.windows[window] = Some(at);
                oracle.redated_windows[window] = oracle.undated_windows[window];
                event = Some("window");
            }
            2 | 3 => {
                let at = now + ahead(case);
                h.observe(
                    windowless(case.draw(gs::booleans()), Some(at)),
                    Kind::SparseIncremental,
                )
                .await;
                oracle.account = oracle.account.max(Some(at));
                event = Some("deadline");
            }
            4 => {
                h.observe(
                    windowless(case.draw(gs::booleans()), None),
                    Kind::SparseIncremental,
                )
                .await;
                oracle.undated = true;
                event = Some("undated");
            }
            9 => {
                let weekly = case.draw(gs::booleans());
                h.observe(
                    windowed(if weekly { 10_080 } else { 300 }, None),
                    Kind::SparseIncremental,
                )
                .await;
                oracle.undated_windows[usize::from(weekly)] = true;
                event = Some("undated window");
            }
            5 => {
                let at = now + ahead(case);
                h.observe(model_limit(OPUS, at), Kind::SparseIncremental)
                    .await;
                oracle.model = Some(at);
                oracle.redated_model = oracle.undated_model;
                event = Some("model");
            }
            10 => {
                h.observe(model_limit(OPUS, None), Kind::SparseIncremental)
                    .await;
                oracle.undated_model = true;
                event = Some("undated model");
            }
            6 => {
                h.observe(healthy(), Kind::SparseIncremental).await;
                if oracle.blocks(now) {
                    event = Some("hint keeps the block");
                }
            }
            7 => {
                h.observe(healthy(), Kind::AuthoritativeFull).await;
                if oracle.blocks(now) {
                    event = Some("full read clears");
                }
                oracle = Oracle::default();
            }
            _ => h.advance_to(now + ahead(case)),
        }
        check(&h, &oracle, reach).await;
        if let Some(event) = event {
            reach.mark(event);
        }
    }
    // Both sides of the moment the last dated cause ends.
    if let Some(end) = oracle.account_end().filter(|end| *end > h.now()) {
        h.advance_to(end - 1);
        check(&h, &oracle, reach).await;
        reach.mark("blocked before the last end");
        h.advance_to(end);
        check(&h, &oracle, reach).await;
        if oracle.undated {
            reach.mark("undated outlasts dated");
        } else if oracle.redated_windows.contains(&true) {
            reach.mark("undated window outlasts its own later reset");
        } else if !oracle.undated_windows.contains(&true) {
            reach.mark("open at the last end");
            if oracle.account.is_some() && oracle.windows.iter().any(Option::is_some) {
                reach.mark("window and deadline together");
            }
        }
    }
    // And of the moment the model's own reset arrives.
    if let Some(end) = oracle.model.filter(|end| *end > h.now()) {
        h.advance_to(end - 1);
        check(&h, &oracle, reach).await;
        h.advance_to(end);
        check(&h, &oracle, reach).await;
        if !oracle.blocks(end) {
            if oracle.redated_model {
                reach.mark("undated model bucket outlasts its own later reset");
            } else if !oracle.undated_model {
                reach.mark("model open at its reset");
            }
        }
    }
}

async fn check(h: &History, oracle: &Oracle, reach: &mut ReachTracker) {
    let now = h.now();
    let blocked = oracle.blocks(now);
    assert_eq!(h.admits(None).await, !blocked, "at {now}: {oracle:?}");
    let model_blocked = oracle.undated_model || oracle.model.is_some_and(|end| now < end);
    assert_eq!(
        h.admits(Some(OPUS)).await,
        !blocked && !model_blocked,
        "model at {now}: {oracle:?}"
    );
    assert_eq!(
        h.admits(Some(SONNET)).await,
        !blocked,
        "other model at {now}: {oracle:?}"
    );
    if model_blocked && !blocked {
        reach.mark("model blocked alone");
    }
}
