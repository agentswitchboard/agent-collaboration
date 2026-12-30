//! Compare each generated action with a two-account model. The status port
//! supplies fixed principals. Fences, reservations, steps and clocks are real.
use super::{
    AntigravityAccountId, AsyncSqliteStateStore, ReachTracker, ReauthResult, Rig, gs, new_identity,
    provider_proxy_database_path,
};
use acp_provider_adapters::antigravity_profile_adapter::{
    AntigravityCliPort, Probe, Usage, UsageBucket,
};
use codex_router_antigravity_pool::{
    AccountReservationGuard, AntigravityAccountPool, ModelFamily, PoolError,
    profile_lock::lock_file, test_support::Capacity,
};
use codex_router_state::antigravity_accounts::AccountAuthState;
use router_clock::RuntimeClock;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{
    fs::{File, TryLockError},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use uuid::Uuid;

const FAMILIES: [ModelFamily; 2] = [ModelFamily::Gemini, ModelFamily::ThirdParty];
const SESSION: &str = "019abcde-f001-7a23-8b45-6789abcdef33";
const SEED: u64 = 0xa673;

#[derive(Default)]
struct Probes {
    status_calls: AtomicUsize,
}
fn usage(index: usize) -> Usage {
    let bucket = |prefix: &str| {
        Some(vec![UsageBucket {
            id: format!("{prefix}-weekly"),
            window: "weekly".into(),
            remaining_fraction: if index == 0 { 0.9 } else { 0.8 },
            reset_time: None,
            disabled: false,
        }])
    };
    Usage {
        gemini: bucket("gemini"),
        third_party: bucket("3p"),
    }
}
impl AntigravityCliPort for Probes {
    fn status<'a>(&'a self, home: &'a Path) -> Probe<'a, Option<String>> {
        Box::pin(async move {
            self.status_calls.fetch_add(1, Ordering::Relaxed);
            Ok(Some(
                if home.ends_with("first") {
                    "first"
                } else {
                    "second"
                }
                .to_owned(),
            ))
        })
    }
    fn usage<'a>(&'a self, home: &'a Path) -> Probe<'a, Usage> {
        Box::pin(async move { Ok(usage(usize::from(home.ends_with("second")))) })
    }
}

#[derive(Clone, Copy, Debug)]
enum Action {
    SelectAndReserve,
    ReleaseReservation,
    MarkExhausted(u8),
    RecordFamilySuccess,
    AdvanceClock(u8),
    RefreshQuota(bool),
    BeginReauth,
    FinishReauth(bool),
    TryLiveDispatchLease(i64),
}
fn draw(case: &hegel::TestCase) -> Action {
    match case.draw(gs::integers::<u8>().max_value(13)) {
        0 | 1 => Action::SelectAndReserve,
        2 => Action::ReleaseReservation,
        3 | 4 => Action::MarkExhausted(case.draw(gs::integers::<u8>().min_value(1).max_value(12))),
        5 => Action::RecordFamilySuccess,
        6 | 7 => Action::AdvanceClock(case.draw(gs::integers::<u8>().min_value(1).max_value(15))),
        8 => Action::RefreshQuota(case.draw(gs::booleans())),
        9 => Action::BeginReauth,
        10 => Action::FinishReauth(case.draw(gs::booleans())),
        11 | 12 => Action::TryLiveDispatchLease(0),
        _ => Action::TryLiveDispatchLease(if case.draw(gs::booleans()) { -1 } else { 1 }),
    }
}

#[derive(Clone, Copy, Debug)]
struct Mark {
    at: i64,
    reset: i64,
}
#[derive(Default)]
struct Model {
    marks: [[Option<Mark>; 2]; 2],
    held: [bool; 2],
    mismatched: [bool; 2],
    attempts: [Option<Uuid>; 2],
    revision: [i64; 2],
    verified_revision: [Option<i64>; 2],
    now: i64,
}
impl Model {
    fn marked(&self, index: usize, family: usize) -> bool {
        self.marks[index][family].is_some_and(|mark| self.now < mark.reset)
    }
    fn refresh(&mut self, index: usize, at: i64) {
        for mark in &mut self.marks[index] {
            if mark.is_some_and(|m| m.at < at) {
                *mark = None;
            }
        }
    }
    fn eligible(&self, i: usize, f: usize) -> bool {
        !self.mismatched[i] && self.attempts[i].is_none() && !self.marked(i, f)
    }
}

struct History {
    rig: Rig,
    pool: Arc<AntigravityAccountPool>,
    _doors: codex_router_antigravity_pool::AccountSlotTable<(), ()>,
    probes: Arc<Probes>,
    db: AsyncSqliteStateStore,
    slots: [Option<AccountReservationGuard>; 2],
    writers: [Option<File>; 2],
    model: Model,
}

impl History {
    async fn new() -> Self {
        let rig = Rig::new().await;
        let probes = Arc::new(Probes::default());
        let pool =
            AntigravityAccountPool::open(rig.path().to_owned(), rig.clock.clone(), probes.clone())
                .await
                .unwrap();
        let db = AsyncSqliteStateStore::open(&provider_proxy_database_path(rig.path()))
            .await
            .unwrap();
        for i in 0..2 {
            pool.deliver_fixture_usage(rig.accounts[i], rig.clock.utc_now(), usage(i));
            let path = rig.profile(i).join(".gemini/antigravity-cli/conversations");
            std::fs::create_dir_all(&path).unwrap();
            let mut steps = SqliteConnection::connect_with(
                &SqliteConnectOptions::new()
                    .filename(path.join(format!("{SESSION}.db")))
                    .create_if_missing(true),
            )
            .await
            .unwrap();
            sqlx::raw_sql("CREATE TABLE steps(idx INTEGER PRIMARY KEY, step_type INTEGER, status INTEGER, step_payload BLOB); INSERT INTO steps VALUES(1,15,3,NULL);").execute(&mut steps).await.unwrap();
            steps.close().await.unwrap();
        }
        Self {
            _doors: rig.bind_selection_doors(&pool),
            rig,
            pool,
            probes,
            db,
            slots: [None, None],
            writers: [None, None],
            model: Model::default(),
        }
    }

    async fn check(&self) {
        assert_eq!(
            self.pool.active_reservations(),
            self.model.held.iter().filter(|held| **held).count()
        );
        for (i, id) in self.rig.accounts.iter().copied().enumerate() {
            assert_eq!(self.slots[i].is_some(), self.model.held[i]);
            let fence = self
                .db
                .read_auth_fence(AntigravityAccountId::try_from(id).unwrap())
                .await
                .unwrap();
            let expected = match self.model.attempts[i] {
                Some(attempt) => AccountAuthState::Reauthenticating(attempt),
                None if self.model.mismatched[i] => AccountAuthState::PrincipalMismatch,
                None => AccountAuthState::Valid,
            };
            assert_eq!(fence.state, expected);
            assert_eq!(fence.revision, self.model.revision[i]);
            for (f, family) in FAMILIES.into_iter().enumerate() {
                let marked = self.model.marked(i, f);
                assert_eq!(self.pool.active_mark(id, family), marked);
                let capacity = self.pool.observed_capacity(id, family);
                if marked {
                    let reset = self.model.marks[i][f].unwrap().reset;
                    let until = self.rig.clock.utc_now()
                        + chrono::TimeDelta::seconds(reset - self.model.now);
                    assert_eq!(capacity, Capacity::Exhausted(Some(until)));
                } else {
                    assert_eq!(capacity, Capacity::Known(if i == 0 { 0.9 } else { 0.8 }));
                }
            }
        }
    }

    async fn apply(&mut self, action: Action, i: usize, f: usize, reach: &mut ReachTracker) {
        let id = self.rig.accounts[i];
        let account = AntigravityAccountId::try_from(id).unwrap();
        let now = self.rig.clock.utc_now();
        let family = FAMILIES[f];
        let mut hits = Vec::new();
        match action {
            Action::SelectAndReserve => {
                for j in 0..2 {
                    if self.model.held[j] {
                        continue;
                    }
                    if !self.model.mismatched[j] && self.model.attempts[j].is_none() {
                        self.model.verified_revision[j] = Some(self.model.revision[j]);
                    }
                    if self.model.eligible(j, f) && self.model.marks[j][f].is_some() {
                        self.model.refresh(j, self.model.now);
                    }
                }
                let expected = (0..2).find(|&j| self.model.eligible(j, f) && !self.model.held[j]);
                let actual = self.pool.select_and_reserve(family).await;
                if let Some(j) = expected {
                    let guard = actual.unwrap();
                    assert_eq!(guard.id(), self.rig.accounts[j]);
                    if j == 1 && self.model.held[0] && self.model.eligible(0, f) {
                        hits.push("parallel slots");
                    }
                    if j == 1 && self.model.marked(0, f) {
                        hits.push("quota switch");
                    }
                    self.slots[j] = Some(guard);
                    self.model.held[j] = true;
                } else if (0..2).any(|j| self.model.eligible(j, f)) {
                    assert!(matches!(actual, Err(PoolError::Busy)));
                    hits.push("busy");
                } else {
                    assert!(matches!(actual, Err(PoolError::NoEligible(_))));
                }
            }
            Action::ReleaseReservation => {
                if self.model.held[i] {
                    hits.push("released");
                }
                self.slots[i].take();
                self.model.held[i] = false;
            }
            Action::MarkExhausted(delay) => {
                self.pool.set_session_family(SESSION.to_owned(), family);
                let reset = now + chrono::TimeDelta::seconds(i64::from(delay));
                let refusal = self
                    .pool
                    .observe_fixture_refusal(id, SESSION, reset)
                    .unwrap();
                assert_eq!(refusal.code, 429);
                self.model.marks[i][f] = Some(Mark {
                    at: self.model.now,
                    reset: self.model.now + i64::from(delay),
                });
                hits.push(if f == 0 {
                    "gemini marked"
                } else {
                    "third party marked"
                });
            }
            Action::RecordFamilySuccess => {
                self.pool.set_session_family(SESSION.to_owned(), family);
                let result = self
                    .pool
                    .inspector(id)
                    .unwrap()
                    .inspect(SESSION, Some(0), "ordinary reply")
                    .await;
                assert!(result.is_none());
                if self.model.marked(i, f) {
                    hits.push("same family cleared");
                }
                if self.model.marked(i, 1 - f) {
                    hits.push("other family retained");
                }
                self.model.marks[i][f] = None;
            }
            Action::AdvanceClock(delta) => {
                let before = self.model.now;
                self.rig
                    .clock
                    .advance(Duration::from_secs(u64::from(delta)))
                    .unwrap();
                self.model.now += i64::from(delta);
                if self
                    .model
                    .marks
                    .iter()
                    .flatten()
                    .flatten()
                    .any(|m| before < m.reset && self.model.now >= m.reset)
                {
                    hits.push("mark expired");
                }
            }
            Action::RefreshQuota(fresher) => {
                let age = if fresher { 0 } else { 240 };
                let at = self.model.now - age;
                for m in self.model.marks[i].iter().flatten() {
                    if self.model.now < m.reset && at < m.at {
                        hits.push("stale retained");
                    }
                    if self.model.now < m.reset && at > m.at {
                        hits.push("positive clears");
                    }
                }
                self.pool.deliver_fixture_usage(
                    id,
                    now - chrono::TimeDelta::seconds(age),
                    usage(i),
                );
                self.model.refresh(i, at);
            }
            Action::BeginReauth => {
                let file = lock_file(self.rig.path(), id).unwrap();
                let taken = file.try_lock();
                if self.model.held[i] || self.writers[i].is_some() {
                    assert!(matches!(taken, Err(TryLockError::WouldBlock)));
                    if self.model.held[i] {
                        hits.push("writer excluded");
                    }
                } else {
                    taken.unwrap();
                    let attempt = new_identity(now).unwrap();
                    self.db
                        .begin_reauth(account, attempt, false, now)
                        .await
                        .unwrap();
                    self.writers[i] = Some(file);
                    self.model.attempts[i] = Some(attempt);
                    self.model.revision[i] += 1;
                    assert!(matches!(
                        self.pool.dispatch_lease(id).await,
                        Err(PoolError::Reauthenticating(_))
                    ));
                    hits.push("dispatch excluded");
                }
            }
            Action::FinishReauth(mismatch) => {
                if let Some(attempt) = self.model.attempts[i].take() {
                    assert!(
                        self.db
                            .finish_reauth(
                                account,
                                new_identity(now).unwrap(),
                                ReauthResult::Valid,
                                now
                            )
                            .await
                            .is_err()
                    );
                    self.db
                        .finish_reauth(
                            account,
                            attempt,
                            if mismatch {
                                ReauthResult::PrincipalMismatch
                            } else {
                                ReauthResult::Valid
                            },
                            now,
                        )
                        .await
                        .unwrap();
                    self.writers[i].take();
                    self.model.revision[i] += 1;
                    self.model.mismatched[i] = mismatch;
                    assert_eq!(self.pool.dispatch_lease(id).await.is_err(), mismatch);
                    if !mismatch {
                        self.model.verified_revision[i] = Some(self.model.revision[i]);
                    }
                    hits.push("stale finisher refused");
                    hits.push(if mismatch {
                        "mismatch"
                    } else {
                        "original principal"
                    });
                }
            }
            Action::TryLiveDispatchLease(revision_offset) => {
                let expected_revision = self.model.revision[i] + revision_offset;
                let eligible = !self.model.mismatched[i]
                    && self.model.attempts[i].is_none()
                    && self.model.revision[i] == expected_revision
                    && self.model.verified_revision[i] == Some(expected_revision);
                let before = self.probes.status_calls.load(Ordering::Relaxed);
                let lease = self
                    .pool
                    .try_live_dispatch_lease(id, expected_revision)
                    .await;
                assert_eq!(lease.is_ok(), eligible, "{action:?} on profile {i}");
                assert_eq!(self.probes.status_calls.load(Ordering::Relaxed), before);
                if let Ok(lease) = lease {
                    assert_eq!(lease.revision, expected_revision);
                }
                hits.push(if eligible {
                    "passive lease"
                } else {
                    "passive refusal"
                });
            }
        }
        self.check().await;
        for label in hits {
            reach.mark(label);
        }
    }
}

#[test]
fn generated_reservations_and_fences_match_the_reference_profile() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut reach = ReachTracker::new(&[
        "parallel slots",
        "quota switch",
        "busy",
        "released",
        "gemini marked",
        "third party marked",
        "same family cleared",
        "other family retained",
        "mark expired",
        "stale retained",
        "positive clears",
        "writer excluded",
        "dispatch excluded",
        "stale finisher refused",
        "mismatch",
        "original principal",
        "passive lease",
        "passive refusal",
    ]);
    eprintln!("pool history seed={SEED:#x}");
    hegel::Hegel::new(|case| {
        let count = case.draw(gs::integers::<u8>().min_value(12).max_value(20));
        let actions = (0..count)
            .map(|_| {
                (
                    draw(&case),
                    usize::from(case.draw(gs::booleans())),
                    usize::from(case.draw(gs::booleans())),
                )
            })
            .collect::<Vec<_>>();
        runtime.block_on(async {
            let mut history = History::new().await;
            for (action, index, family) in actions {
                history.apply(action, index, family, &mut reach).await;
            }
            drop(history.slots);
            assert_eq!(history.pool.active_reservations(), 0);
        });
    })
    .settings(hegel::Settings::new().test_cases(120).seed(Some(SEED)))
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}
