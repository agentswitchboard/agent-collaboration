//! Hegel property tests for `WakingNotices` joined with `BusyNotices` and `NoticeHistory`
//! (T-0257 Proof #7).

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use hegel::{Hegel, Settings, TestCase, generators as gs};

use super::t;
use crate::{
    approval_notice_history::{NoticeHistory, NoticeResult, NoticeStart},
    approval_notice_queue::{
        BusyNotices, DrainSettlement, MAX_BUSY_NOTICES, NoticeBatch, Retained,
    },
    approval_notice_wake::{WakeAction, WakeKeep, WakeLoadEnd, WakePhase, WakingNotices},
};

#[derive(Clone, Debug)]
enum Step {
    Notice { session: u8, id: u8 },
    LoadLoaded { session: u8 },
    LoadGoneForGood { session: u8 },
    LoadLiveElsewhere { session: u8, settle_mask: u8 },
    LoadFailed { session: u8 },
    TimeReached { session: u8 },
    Advance { secs: u64 },
    Close { session: u8 },
    Stop { session: u8 },
    ReplaceRun { session: u8 },
    DrainIdle { session: u8 },
}

#[derive(Default)]
struct Model {
    wakes: WakingNotices<u8, u8>,
    busy: BusyNotices<u8, u16, u8>,
    history: NoticeHistory<(u8, u8)>,
    live_run: BTreeMap<u8, Option<u16>>,
    next_run: BTreeMap<u8, u16>,
    now: u64,
    /// When each `(session, id)` was last told, so we verify no notice is ever told twice
    /// inside `NoticeHistory`'s 65-minute retention window (longer than Central's 1-hour
    /// approval window).
    told_at: BTreeMap<(u8, u8), u64>,
    /// Every `(session, id)` logged as dropped by the product (given up, expired, or run ended).
    logged_drop: BTreeSet<(u8, u8)>,
    /// Every `(session, id)` dropped silently on Router stop (Central re-offers on reconnect).
    stopped_for_restart: BTreeSet<(u8, u8)>,
    /// Every `(session, id)` offered so far (within the 64-id non-overflow tracking set).
    offered_unoverflowed: BTreeSet<(u8, u8)>,
    overflowed_sessions: BTreeSet<u8>,
    /// Active concurrent loads per session (must never exceed 1).
    in_flight_loads: BTreeMap<u8, u32>,
    branches: BTreeMap<&'static str, usize>,
}

impl Model {
    fn hit(&mut self, branch: &'static str) {
        *self.branches.entry(branch).or_default() += 1;
    }

    fn record_logged_drop(&mut self, session: u8, batch: &NoticeBatch<u8>) {
        for id in batch.ids() {
            self.logged_drop.insert((session, *id));
        }
    }

    fn record_stopped(&mut self, session: u8, batch: &NoticeBatch<u8>) {
        for id in batch.ids() {
            self.stopped_for_restart.insert((session, *id));
        }
    }

    fn drop_busy_run(&mut self, session: u8, run: u16) {
        if let Some(batch) = self.busy.discard(&session, run) {
            self.record_logged_drop(session, &batch);
        }
    }

    fn record_told(&mut self, session: u8, id: u8) {
        if let Some(previous) = self.told_at.insert((session, id), self.now) {
            assert!(
                self.now.saturating_sub(previous) > 3900,
                "notice ({session}, {id}) was told twice within 65 minutes (at {previous}s and {}s)",
                self.now
            );
        }
    }

    fn apply(&mut self, step: Step) {
        match step {
            Step::Notice { session, id } => {
                // If already told within history retention, NoticeHistory prevents a second tell.
                let now_dur = Duration::from_secs(self.now);
                let start = self.history.begin((session, id), now_dur);
                if matches!(start, NoticeStart::AlreadyHandled | NoticeStart::Join) {
                    self.hit("history_dedup");
                    return;
                }
                // If live run exists and no active wake, retain in busy queue.
                if let Some(Some(run)) = self.live_run.get(&session).copied()
                    && !self.wakes.is_active(&session)
                {
                    let _ = self
                        .history
                        .settle(&(session, id), NoticeResult::DefiniteFailure);
                    let _ = self.busy.retain(&session, run, id);
                    if !self.overflowed_sessions.contains(&session) {
                        self.offered_unoverflowed.insert((session, id));
                    }
                    self.hit("live_busy_keep");
                    return;
                }
                let _ = self
                    .history
                    .settle(&(session, id), NoticeResult::DefiniteFailure);
                let keep = self.wakes.keep(&session, id, t(self.now));
                match keep {
                    WakeKeep::StartWake { attempt } => {
                        assert_eq!(attempt, 1);
                        assert!(
                            self.in_flight_loads.insert(session, attempt).is_none(),
                            "two concurrent loads for session {session}"
                        );
                        self.hit("start_wake");
                    }
                    WakeKeep::JoinedLoading => {
                        assert!(self.in_flight_loads.contains_key(&session));
                        self.hit("joined_loading");
                    }
                    WakeKeep::WakeNow { attempt } => {
                        assert!(
                            self.in_flight_loads.insert(session, attempt).is_none(),
                            "two concurrent loads for session {session}"
                        );
                        self.hit("wake_now");
                    }
                    WakeKeep::Duplicate => {
                        self.hit("duplicate");
                    }
                }
                if self.wakes.batch_ids(&session).len() >= MAX_BUSY_NOTICES {
                    self.overflowed_sessions.insert(session);
                }
                if !self.overflowed_sessions.contains(&session) {
                    self.offered_unoverflowed.insert((session, id));
                }
            }
            Step::LoadLoaded { session } => {
                let Some(attempt) = self.in_flight_loads.remove(&session) else {
                    return;
                };
                // Simulate load making a new live run (or occasionally dying right after load).
                let run = {
                    let entry = self.next_run.entry(session).or_insert(0);
                    *entry = entry.saturating_add(1);
                    *entry
                };
                self.live_run.insert(session, Some(run));
                let action =
                    self.wakes
                        .on_load_ended(&session, attempt, WakeLoadEnd::Loaded, t(self.now));
                let WakeAction::HandOver(batch) = action else {
                    panic!("expected HandOver for loading attempt {attempt}: {action:?}");
                };
                if batch.overflowed() {
                    self.overflowed_sessions.insert(session);
                }
                let retained = self.busy.retain_batch(&session, run, batch);
                assert_ne!(retained, Retained::Stale);
                self.hit("loaded_handoff");
            }
            Step::LoadGoneForGood { session } => {
                let Some(attempt) = self.in_flight_loads.remove(&session) else {
                    return;
                };
                let WakeAction::GiveUp(batch) = self.wakes.on_load_ended(
                    &session,
                    attempt,
                    WakeLoadEnd::GoneForGood,
                    t(self.now),
                ) else {
                    panic!("expected GiveUp");
                };
                self.record_logged_drop(session, &batch);
                self.hit("gone_for_good");
            }
            Step::LoadLiveElsewhere {
                session,
                settle_mask,
            } => {
                let Some(attempt) = self.in_flight_loads.remove(&session) else {
                    return;
                };
                let mut settled = Vec::new();
                for (idx, id) in self.wakes.batch_ids(&session).into_iter().enumerate() {
                    if (settle_mask >> (idx % 8)) & 1 == 1 {
                        let start = self
                            .history
                            .begin((session, id), Duration::from_secs(self.now));
                        if matches!(start, NoticeStart::First | NoticeStart::Repeat) {
                            let _ = self.history.settle(&(session, id), NoticeResult::Taken);
                            self.record_told(session, id);
                        }
                        settled.push(id);
                    }
                }
                let outcome = WakeLoadEnd::LiveElsewhere { settled };
                match self
                    .wakes
                    .on_load_ended(&session, attempt, outcome, t(self.now))
                {
                    WakeAction::Done => self.hit("live_elsewhere_all_settled"),
                    WakeAction::Wait { .. } => self.hit("live_elsewhere_partial"),
                    WakeAction::Expired(batch) => {
                        self.record_logged_drop(session, &batch);
                        self.hit("expired");
                    }
                    other @ (WakeAction::Load { .. }
                    | WakeAction::HandOver(_)
                    | WakeAction::GiveUp(_)) => {
                        panic!("unexpected live_elsewhere action: {other:?}")
                    }
                }
            }
            Step::LoadFailed { session } => {
                let Some(attempt) = self.in_flight_loads.remove(&session) else {
                    return;
                };
                match self.wakes.on_load_ended(
                    &session,
                    attempt,
                    WakeLoadEnd::FailedForNow,
                    t(self.now),
                ) {
                    WakeAction::Wait { .. } => self.hit("failed_wait"),
                    WakeAction::Expired(batch) => {
                        self.record_logged_drop(session, &batch);
                        self.hit("expired");
                    }
                    other @ (WakeAction::Load { .. }
                    | WakeAction::HandOver(_)
                    | WakeAction::GiveUp(_)
                    | WakeAction::Done) => panic!("unexpected failed action: {other:?}"),
                }
            }
            Step::TimeReached { session } => {
                if self.in_flight_loads.contains_key(&session) {
                    return;
                }
                match self.wakes.on_time_reached(&session, t(self.now)) {
                    WakeAction::Load { attempt } => {
                        assert!(self.in_flight_loads.insert(session, attempt).is_none());
                        self.hit("timer_retry");
                    }
                    WakeAction::Expired(batch) => {
                        self.record_logged_drop(session, &batch);
                        self.hit("expired");
                    }
                    WakeAction::Wait { .. } | WakeAction::Done => {}
                    other @ (WakeAction::HandOver(_) | WakeAction::GiveUp(_)) => {
                        panic!("unexpected time action: {other:?}")
                    }
                }
            }
            Step::Advance { secs } => self.now = self.now.saturating_add(secs),
            Step::Close { session } => {
                self.in_flight_loads.remove(&session);
                if let WakeAction::GiveUp(batch) = self.wakes.on_closed(&session) {
                    self.record_logged_drop(session, &batch);
                    self.hit("closed");
                }
                if let Some(Some(run)) = self.live_run.insert(session, None) {
                    self.drop_busy_run(session, run);
                }
            }
            Step::Stop { session } => {
                self.in_flight_loads.remove(&session);
                if let Some(batch) = self.wakes.on_stopped(&session) {
                    self.record_stopped(session, &batch);
                    self.hit("stopped");
                }
                if let Some(Some(run)) = self.live_run.insert(session, None)
                    && let Some(batch) = self.busy.discard(&session, run)
                {
                    self.record_stopped(session, &batch);
                }
            }
            Step::ReplaceRun { session } => {
                let prev = self.live_run.get(&session).copied().flatten();
                let entry = self.next_run.entry(session).or_insert(0);
                *entry = entry.saturating_add(1);
                let next = *entry;
                if let Some(old) = prev {
                    self.drop_busy_run(session, old);
                }
                self.live_run.insert(session, Some(next));
                self.hit("run_replaced");
            }
            Step::DrainIdle { session } => {
                let Some(Some(run)) = self.live_run.get(&session).copied() else {
                    return;
                };
                let Some(mut batch) = self.busy.take(&session, run) else {
                    return;
                };
                let mut claimed = Vec::new();
                for id in batch.ids().to_vec() {
                    let start = self
                        .history
                        .begin((session, id), Duration::from_secs(self.now));
                    if matches!(start, NoticeStart::First | NoticeStart::Repeat) {
                        claimed.push(id);
                    }
                }
                batch.retain_ids(|id| claimed.contains(id));
                for id in &claimed {
                    let _ = self.history.settle(&(session, *id), NoticeResult::Taken);
                    self.record_told(session, *id);
                }
                let _ = self
                    .busy
                    .settle(&session, run, batch, DrainSettlement::Accepted);
                self.hit("drained");
            }
        }
    }

    fn assert_invariants(&self) {
        // Every active wake with phase Loading matches in_flight_loads exactly.
        for (&session, &attempt) in &self.in_flight_loads {
            assert_eq!(
                self.wakes.phase(&session),
                Some(WakePhase::Loading { attempt })
            );
        }
        // No un-overflowed notice was ever lost silently: it is still held in wakes or busy,
        // was told once, was logged as dropped by the product, or was dropped on Router stop
        // for Central to re-offer at reconnect.
        for &(session, id) in &self.offered_unoverflowed {
            if self.overflowed_sessions.contains(&session) {
                continue;
            }
            let in_wake = self.wakes.holds(&session, &id);
            let in_busy = self
                .live_run
                .get(&session)
                .copied()
                .flatten()
                .is_some_and(|run| self.busy.holds(&session, run, &id));
            let told = self.told_at.contains_key(&(session, id));
            let logged = self.logged_drop.contains(&(session, id));
            let stopped = self.stopped_for_restart.contains(&(session, id));
            assert!(
                in_wake || in_busy || told || logged || stopped,
                "notice ({session}, {id}) disappeared without delivery, log, or host stop"
            );
        }
    }
}

fn draw_step(tc: &TestCase) -> Step {
    let session = tc.draw(gs::integers::<u8>().min_value(0).max_value(1));
    match tc.draw(gs::integers::<u8>().min_value(0).max_value(14)) {
        0 | 1 => Step::Notice {
            session,
            id: tc.draw(gs::integers::<u8>().min_value(0).max_value(7)),
        },
        2 => Step::LoadLoaded { session },
        3 => Step::LoadGoneForGood { session },
        4 => Step::LoadLiveElsewhere {
            session,
            settle_mask: tc.draw(gs::integers::<u8>()),
        },
        5 | 6 => Step::LoadFailed { session },
        7 | 8 => Step::TimeReached { session },
        9 | 10 => Step::Advance {
            secs: tc.draw(gs::sampled_from(vec![15_u64, 30, 300, 3600])),
        },
        11 => Step::Close { session },
        12 => Step::Stop { session },
        13 => Step::ReplaceRun { session },
        _ => Step::DrainIdle { session },
    }
}

#[test]
fn generated_wake_orders_never_lose_duplicate_or_overlap_loads() {
    let seen = std::sync::Mutex::new(BTreeMap::<&'static str, usize>::new());
    Hegel::new(|tc: TestCase| {
        let mut model = Model::default();
        for _ in 0..tc.draw(gs::integers::<usize>().min_value(1).max_value(40)) {
            model.apply(draw_step(&tc));
            model.assert_invariants();
        }
        let mut totals = seen.lock().unwrap();
        for (branch, hits) in model.branches {
            *totals.entry(branch).or_default() += hits;
        }
    })
    .settings(Settings::new().test_cases(200))
    .run();

    let totals = seen.into_inner().unwrap();
    let required = [
        "start_wake",
        "joined_loading",
        "wake_now",
        "duplicate",
        "loaded_handoff",
        "gone_for_good",
        "live_elsewhere_all_settled",
        "live_elsewhere_partial",
        "failed_wait",
        "timer_retry",
        "expired",
        "closed",
        "stopped",
        "run_replaced",
        "drained",
    ];
    for branch in required {
        assert!(
            totals.get(branch).copied().unwrap_or(0) > 0,
            "property campaign never reached branch {branch:?}: {totals:?}"
        );
    }
}
