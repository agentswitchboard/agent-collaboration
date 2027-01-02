//! Hegel property tests for `WakingNotices` joined with `BusyNotices` and `NoticeHistory`
//! (T-0257 Proof #7 & Change 3 per-request UTC expiry).

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use hegel::{Hegel, Settings, TestCase, generators as gs};

use super::reading;
use crate::{
    approval_notice_history::{NoticeHistory, NoticeResult, NoticeStart},
    approval_notice_queue::{
        BusyNotices, DrainSettlement, MAX_BUSY_NOTICES, NoticeBatch, Retained,
    },
    approval_notice_wake::{
        WAKE_EXPIRY_WINDOW, WakeAction, WakeClockReading, WakeKeep, WakeLoadEnd, WakePhase,
        WakingNotices,
    },
};

#[derive(Clone, Debug)]
enum Step {
    Notice {
        session: u8,
        id: u8,
    },
    LoadLoaded {
        session: u8,
    },
    LoadGoneForGood {
        session: u8,
    },
    LoadLiveElsewhere {
        session: u8,
        settle_mask: u8,
        give_up_remaining: bool,
    },
    LoadFailed {
        session: u8,
    },
    TimeReached {
        session: u8,
    },
    Advance {
        mono_secs: u64,
        utc_secs: u64,
    },
    Close {
        session: u8,
    },
    Stop {
        session: u8,
    },
    ReplaceRun {
        session: u8,
    },
    DrainIdle {
        session: u8,
    },
}

#[derive(Default)]
struct Model {
    wakes: WakingNotices<u8, u8>,
    busy: BusyNotices<u8, u16, u8>,
    history: NoticeHistory<(u8, u8)>,
    live_run: BTreeMap<u8, Option<u16>>,
    next_run: BTreeMap<u8, u16>,
    mono_now: u64,
    utc_now: u64,
    /// When each `(session, id)` was kept in the active wake (UTC secs) to prove no request
    /// older than 1 hour is ever handed over to `BusyNotices`.
    wake_kept_utc: BTreeMap<(u8, u8), u64>,
    /// When each `(session, id)` was last told, so we verify no notice is ever told twice
    /// inside `NoticeHistory`'s 65-minute retention window.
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
    fn now(&self) -> WakeClockReading {
        reading(self.mono_now, self.utc_now)
    }

    fn hit(&mut self, branch: &'static str) {
        *self.branches.entry(branch).or_default() += 1;
    }

    fn record_logged_drop(&mut self, session: u8, batch: &NoticeBatch<u8>) {
        for id in batch.ids() {
            self.logged_drop.insert((session, *id));
            self.wake_kept_utc.remove(&(session, *id));
        }
    }

    fn record_stopped(&mut self, session: u8, batch: &NoticeBatch<u8>) {
        for id in batch.ids() {
            self.stopped_for_restart.insert((session, *id));
            self.wake_kept_utc.remove(&(session, *id));
        }
    }

    fn drop_busy_run(&mut self, session: u8, run: u16) {
        if let Some(batch) = self.busy.discard(&session, run) {
            self.record_logged_drop(session, &batch);
        }
    }

    fn record_told(&mut self, session: u8, id: u8) {
        if let Some(previous) = self.told_at.insert((session, id), self.mono_now) {
            assert!(
                self.mono_now.saturating_sub(previous) > 3900,
                "notice ({session}, {id}) was told twice within 65 minutes (at {previous}s and {}s)",
                self.mono_now
            );
        }
    }

    fn apply(&mut self, step: Step) {
        match step {
            Step::Notice { session, id } => {
                let now_dur = Duration::from_secs(self.mono_now);
                let start = self.history.begin((session, id), now_dur);
                if matches!(start, NoticeStart::AlreadyHandled | NoticeStart::Join) {
                    self.hit("history_dedup");
                    return;
                }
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
                let outcome = self.wakes.keep(&session, id, self.now());
                if let Some(expired) = outcome.expired {
                    self.record_logged_drop(session, &expired);
                    self.hit("expired");
                }
                match outcome.keep {
                    WakeKeep::StartWake { attempt } => {
                        assert_eq!(attempt, 1);
                        assert!(
                            self.in_flight_loads.insert(session, attempt).is_none(),
                            "two concurrent loads for session {session}"
                        );
                        self.wake_kept_utc.insert((session, id), self.utc_now);
                        self.hit("start_wake");
                    }
                    WakeKeep::StartWakeWaiting { .. } => {
                        self.wake_kept_utc.insert((session, id), self.utc_now);
                        self.hit("start_wake");
                    }
                    WakeKeep::JoinedLoading => {
                        assert!(self.in_flight_loads.contains_key(&session));
                        self.wake_kept_utc.insert((session, id), self.utc_now);
                        self.hit("joined_loading");
                    }
                    WakeKeep::WakeNow { attempt } => {
                        assert!(
                            self.in_flight_loads.insert(session, attempt).is_none(),
                            "two concurrent loads for session {session}"
                        );
                        self.wake_kept_utc.insert((session, id), self.utc_now);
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
                let run = {
                    let entry = self.next_run.entry(session).or_insert(0);
                    *entry = entry.saturating_add(1);
                    *entry
                };
                self.live_run.insert(session, Some(run));
                let step =
                    self.wakes
                        .on_load_ended(&session, attempt, WakeLoadEnd::Loaded, self.now());
                if let Some(expired) = step.expired {
                    self.record_logged_drop(session, &expired);
                    self.hit("expired");
                }
                match step.action {
                    WakeAction::HandOver(batch) => {
                        for id in batch.ids() {
                            if let Some(kept_at) = self.wake_kept_utc.remove(&(session, *id)) {
                                assert!(
                                    self.utc_now < kept_at + WAKE_EXPIRY_WINDOW.as_secs(),
                                    "expired request ({session}, {id}) was handed over to Lead"
                                );
                            }
                        }
                        if batch.overflowed() {
                            self.overflowed_sessions.insert(session);
                        }
                        let retained = self.busy.retain_batch(&session, run, batch);
                        assert_ne!(retained, Retained::Stale);
                        self.hit("loaded_handoff");
                    }
                    WakeAction::Expired(batch) => {
                        self.record_logged_drop(session, &batch);
                        self.hit("expired");
                    }
                    other @ (WakeAction::Load { .. }
                    | WakeAction::Wait { .. }
                    | WakeAction::GiveUp(_)
                    | WakeAction::Done) => {
                        panic!("unexpected Loaded action for attempt {attempt}: {other:?}")
                    }
                }
            }
            Step::LoadGoneForGood { session } => {
                let Some(attempt) = self.in_flight_loads.remove(&session) else {
                    return;
                };
                let step = self.wakes.on_load_ended(
                    &session,
                    attempt,
                    WakeLoadEnd::GoneForGood,
                    self.now(),
                );
                if let Some(expired) = step.expired {
                    self.record_logged_drop(session, &expired);
                    self.hit("expired");
                }
                match step.action {
                    WakeAction::GiveUp(batch) => {
                        self.record_logged_drop(session, &batch);
                        self.hit("gone_for_good");
                    }
                    WakeAction::Expired(batch) => {
                        self.record_logged_drop(session, &batch);
                        self.hit("expired");
                    }
                    other @ (WakeAction::Load { .. }
                    | WakeAction::Wait { .. }
                    | WakeAction::HandOver(_)
                    | WakeAction::Done) => panic!("unexpected GoneForGood action: {other:?}"),
                }
            }
            Step::LoadLiveElsewhere {
                session,
                settle_mask,
                give_up_remaining,
            } => {
                let Some(attempt) = self.in_flight_loads.remove(&session) else {
                    return;
                };
                let mut settled = Vec::new();
                for (idx, id) in self.wakes.batch_ids(&session).into_iter().enumerate() {
                    if (settle_mask >> (idx % 8)) & 1 == 1 {
                        let start = self
                            .history
                            .begin((session, id), Duration::from_secs(self.mono_now));
                        if matches!(start, NoticeStart::First | NoticeStart::Repeat) {
                            let _ = self.history.settle(&(session, id), NoticeResult::Taken);
                            self.record_told(session, id);
                        }
                        self.wake_kept_utc.remove(&(session, id));
                        settled.push(id);
                    }
                }
                let outcome = WakeLoadEnd::LiveElsewhere {
                    settled,
                    give_up_remaining,
                };
                let step = self
                    .wakes
                    .on_load_ended(&session, attempt, outcome, self.now());
                if let Some(expired) = step.expired {
                    self.record_logged_drop(session, &expired);
                    self.hit("expired");
                }
                match step.action {
                    WakeAction::Done => self.hit("live_elsewhere_all_settled"),
                    WakeAction::Wait { .. } => self.hit("live_elsewhere_partial"),
                    WakeAction::GiveUp(batch) => {
                        self.record_logged_drop(session, &batch);
                        self.hit("live_elsewhere_fallback");
                    }
                    WakeAction::Expired(batch) => {
                        self.record_logged_drop(session, &batch);
                        self.hit("expired");
                    }
                    other @ (WakeAction::Load { .. } | WakeAction::HandOver(_)) => {
                        panic!("unexpected live_elsewhere action: {other:?}")
                    }
                }
            }
            Step::LoadFailed { session } => {
                let Some(attempt) = self.in_flight_loads.remove(&session) else {
                    return;
                };
                let step = self.wakes.on_load_ended(
                    &session,
                    attempt,
                    WakeLoadEnd::FailedForNow,
                    self.now(),
                );
                if let Some(expired) = step.expired {
                    self.record_logged_drop(session, &expired);
                    self.hit("expired");
                }
                match step.action {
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
                let step = self.wakes.on_time_reached(&session, self.now());
                if let Some(expired) = step.expired {
                    self.record_logged_drop(session, &expired);
                    self.hit("expired");
                }
                match step.action {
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
            Step::Advance {
                mono_secs,
                utc_secs,
            } => {
                self.mono_now = self.mono_now.saturating_add(mono_secs);
                self.utc_now = self.utc_now.saturating_add(utc_secs);
            }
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
                        .begin((session, id), Duration::from_secs(self.mono_now));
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
        for (&session, &attempt) in &self.in_flight_loads {
            assert_eq!(
                self.wakes.phase(&session),
                Some(WakePhase::Loading { attempt })
            );
        }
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
    match tc.draw(gs::integers::<u8>().min_value(0).max_value(21)) {
        0..=2 => Step::Notice {
            session,
            id: tc.draw(gs::integers::<u8>().min_value(0).max_value(7)),
        },
        3 | 4 => Step::LoadLoaded { session },
        5 => Step::LoadGoneForGood { session },
        6 | 7 => Step::LoadLiveElsewhere {
            session,
            settle_mask: tc.draw(gs::integers::<u8>()),
            give_up_remaining: tc.draw(gs::booleans()),
        },
        8..=10 => Step::LoadFailed { session },
        11..=13 => Step::TimeReached { session },
        14..=16 => {
            let mono_secs = tc.draw(gs::sampled_from(vec![15_u64, 30, 60, 120, 240, 300, 3600]));
            let sleep_jump = tc.draw(gs::sampled_from(vec![0_u64, 0, 0, 0, 7200]));
            Step::Advance {
                mono_secs,
                utc_secs: mono_secs.saturating_add(sleep_jump),
            }
        }
        17 => Step::Close { session },
        18 => Step::Stop { session },
        19 => Step::ReplaceRun { session },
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
    .settings(Settings::new().test_cases(500))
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
        "live_elsewhere_fallback",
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
