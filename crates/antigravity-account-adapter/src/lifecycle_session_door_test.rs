//! Compare the real boot and session doors with a ledger of requests and acknowledgements.
//! A crash forgets all acknowledgements and pending requests, but never forgets a pin.
use super::*;
use crate::session_coordinator::tests::prepare_boot_history;
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use std::collections::BTreeSet;

const SEED: u64 = 0xa623;
const SESSION_COUNT: usize = 3;
const VALID_CONFIRMATION: u8 = 4;

#[derive(Clone, Copy)]
enum Worker {
    Stopped,
    Waiting,
    Running,
    CoolingUntil(i64),
}

struct Model {
    generation: u64,
    worker: Worker,
    known: BTreeSet<usize>,
    requested: BTreeMap<usize, LaunchMode>,
    acknowledged: BTreeSet<usize>,
}

impl Model {
    fn lose_worker(&mut self, now: i64) {
        self.worker = Worker::CoolingUntil(now + 1_000);
        self.requested.clear();
        self.acknowledged.clear();
    }

    fn epoch(&self) -> DoorEpoch {
        (0..self.generation).fold(DoorEpoch::initial(), |epoch, _| epoch.next().unwrap())
    }
}

struct History {
    owner: AntigravityDoorLifecycleOwner,
    clock: Arc<router_clock::ManualClock>,
    home: AntigravityProfileHome,
    boot: AntigravityLaunchSpec,
    sessions: [SessionRef; SESSION_COUNT],
    model: Model,
}

impl History {
    async fn new(seed: u8) -> Self {
        let (owner, clock, home, boot) = prepare_boot_history(seed).await;
        let sessions = std::array::from_fn(|index| SessionRef {
            machine_id: String::from(home.profile_id).parse().unwrap(),
            session_id: format!("session-{index}").parse().unwrap(),
        });
        Self {
            owner,
            clock,
            home,
            boot,
            sessions,
            model: Model {
                generation: 1,
                worker: Worker::Waiting,
                known: BTreeSet::new(),
                requested: BTreeMap::new(),
                acknowledged: BTreeSet::new(),
            },
        }
    }

    fn restore(&self, index: usize) -> LaunchMode {
        LaunchMode::RestorePinned {
            session: self.sessions[index].clone(),
        }
    }

    fn check(&self) {
        let id = self.home.profile_id;
        let epoch = self.model.epoch();
        let state = match self.model.worker {
            Worker::Stopped => RuntimeState::Stopped { last_epoch: epoch },
            Worker::Waiting => RuntimeState::Starting { epoch },
            Worker::Running => RuntimeState::Ready { epoch },
            Worker::CoolingUntil(backoff_until_ms) => RuntimeState::Unhealthy {
                last_epoch: epoch,
                backoff_until_ms,
            },
        };
        assert_eq!(self.owner.door_state(id), Some(state));
        for (index, session) in self.sessions.iter().enumerate() {
            let allowed = self.model.acknowledged.contains(&index);
            assert_eq!(
                self.owner.validate_warm_dispatch(session, id).is_ok(),
                allowed
            );
            let mut observed = DoorEpoch::initial();
            for _ in 0..=self.model.generation {
                assert_eq!(
                    self.owner
                        .validate_prompt_dispatch(session, id, observed)
                        .is_ok(),
                    allowed && observed == epoch,
                    "session {index}, epoch {observed:?}"
                );
                observed = observed.next().unwrap();
            }
        }
    }

    fn check_startup(&mut self, case: &hegel::TestCase, reach: &mut ReachTracker) {
        assert_eq!(self.boot.mode, LaunchMode::Create);
        assert_eq!(self.boot.profile_id, self.home.profile_id);
        assert_eq!(self.boot.epoch.value(), 1);
        self.check();
        reach.mark("boot prepared");
        let mut wrong = self.boot.clone();
        let fault = match case.draw(gs::integers::<u8>().max_value(2)) {
            0 => {
                wrong.mode = self.restore(0);
                "boot restore refused"
            }
            1 => {
                wrong.profile_home.push("wrong");
                "boot home refused"
            }
            _ => {
                wrong.epoch = DoorEpoch::initial();
                "boot stale epoch refused"
            }
        };
        assert!(self.owner.confirm_startup(&wrong).is_err());
        self.check();
        reach.mark(fault);
        match case.draw(gs::integers::<u8>().max_value(2)) {
            0 => {
                self.owner.confirm_startup(&self.boot).unwrap();
                self.model.worker = Worker::Running;
                assert!(self.owner.confirm_startup(&self.boot).is_err());
                self.check();
                reach.mark("boot confirmed without pin");
            }
            1 => {
                self.owner
                    .fail_door_start(self.home.profile_id, self.boot.epoch)
                    .unwrap();
                self.model.lose_worker(self.clock.now_ms());
                assert!(self.owner.confirm_startup(&self.boot).is_err());
                self.check();
                reach.mark("failed boot fenced");
            }
            _ => {}
        }
    }

    fn prepare(&mut self, index: usize, restore: bool, reach: &mut ReachTracker) {
        let mode = if restore {
            self.restore(index)
        } else {
            LaunchMode::Create
        };
        let session = &self.sessions[index];
        let result = self.owner.prepare_session_door(&self.home, session, &mode);
        let refused = if !restore && self.model.known.contains(&index) {
            Some("create on pinned refused")
        } else if restore && self.model.requested.contains_key(&index) {
            Some("restore on starting refused")
        } else if restore && self.model.acknowledged.contains(&index) {
            Some("restore on live refused")
        } else {
            None
        };
        if let Some(label) = refused {
            assert!(matches!(result, Err(Error::PinnedSessionFenced { .. })));
            self.check();
            reach.mark(label);
            return;
        }
        let cold_entry = self.model.generation == 0;
        let label = match self.model.worker {
            Worker::CoolingUntil(until) if self.clock.now_ms() < until => {
                assert!(matches!(result, Err(Error::DoorUnavailable)));
                self.check();
                reach.mark("backoff enforced");
                return;
            }
            Worker::Stopped | Worker::CoolingUntil(_) => {
                let label = match self.model.generation {
                    0 => "session opens first worker",
                    _ if matches!(self.model.worker, Worker::Stopped) => {
                        "session restarts stopped worker"
                    }
                    _ => "restart after backoff",
                };
                self.model.generation += 1;
                self.model.worker = Worker::Waiting;
                label
            }
            Worker::Running => "join ready",
            Worker::Waiting => "join starting",
        };
        assert_eq!(result.unwrap().value(), self.model.generation);
        let first = self.model.known.insert(index);
        self.model.requested.insert(index, mode);
        self.check();
        reach.mark(label);
        reach.mark(match (restore, first || cold_entry) {
            (false, _) => "create prepared",
            (true, true) => "cold restore prepared",
            (true, false) => "fenced session restored",
        });
        reach.mark("prepared denies prompt and warm");
    }

    fn reject_bad_entry(&mut self, index: usize, reach: &mut ReachTracker) {
        let session = &self.sessions[index];
        let wrong_session = self.restore((index + 1) % SESSION_COUNT);
        assert!(matches!(
            self.owner
                .prepare_session_door(&self.home, session, &wrong_session),
            Err(Error::PinnedSessionFenced { .. })
        ));
        self.check();
        if !self.model.requested.contains_key(&index) && !self.model.acknowledged.contains(&index) {
            reach.mark("wrong restore session refused at entry");
        }
        let mut moved = self.home.clone();
        if self.model.known.contains(&index) {
            moved.profile_id = crate::test_fixtures::id(255);
            assert!(matches!(
                self.owner
                    .prepare_session_door(&moved, session, &self.restore(index)),
                Err(Error::PinnedProfileMismatch { .. })
            ));
            self.check();
            reach.mark("wrong pinned profile refused");
        } else {
            moved.home.push("other");
            assert!(matches!(
                self.owner
                    .prepare_session_door(&moved, session, &LaunchMode::Create),
                Err(Error::InvalidProfileDirectory { .. })
            ));
            self.check();
            reach.mark("moved home refused");
        }
    }

    fn confirm(&mut self, index: usize, fault: u8, reach: &mut ReachTracker) {
        let session = &self.sessions[index];
        let mut spec = self.boot.clone();
        spec.epoch = self.model.epoch();
        let Some(mode) = self.model.requested.get(&index) else {
            assert!(matches!(
                self.owner.confirm_session(session, &spec),
                Err(Error::PinnedSessionFenced { .. })
            ));
            self.check();
            reach.mark("unsolicited confirm refused");
            return;
        };
        spec.mode = mode.clone();
        let refused = match fault {
            0 => {
                spec.epoch = DoorEpoch::initial();
                Some("stale confirm refused")
            }
            1 => {
                spec.profile_home.push("other");
                Some("wrong home refused")
            }
            2 => match mode {
                LaunchMode::Create => {
                    spec.mode = self.restore(index);
                    Some("restore for create refused")
                }
                LaunchMode::RestorePinned { .. } => {
                    spec.mode = LaunchMode::Create;
                    Some("create for restore refused")
                }
            },
            3 if matches!(mode, LaunchMode::RestorePinned { .. }) => {
                spec.mode = self.restore((index + 1) % SESSION_COUNT);
                Some("wrong restore session refused at confirm")
            }
            _ => None,
        };
        let result = self.owner.confirm_session(session, &spec);
        if let Some(label) = refused {
            assert!(
                matches!(result, Err(Error::PinnedSessionFenced { .. })),
                "{label}"
            );
            self.check();
            reach.mark(label);
            return;
        }
        let handle = result.unwrap();
        assert!(handle.is_alive());
        assert_eq!(handle.expected_epoch().value(), self.model.generation);
        let already_running = matches!(self.model.worker, Worker::Running);
        self.model.worker = Worker::Running;
        self.model.requested.remove(&index);
        self.model.acknowledged.insert(index);
        self.check();
        reach.mark(if already_running {
            "confirmed on ready"
        } else {
            "confirmed new worker"
        });
        reach.mark(if matches!(spec.mode, LaunchMode::Create) {
            "create dispatches"
        } else {
            "restore dispatches"
        });
    }

    fn fail(&mut self, index: usize, reach: &mut ReachTracker) {
        let session = &self.sessions[index];
        let id = self.home.profile_id;
        let epoch = self.model.epoch();
        let result = self.owner.fail_session(session, id, epoch);
        if self.model.requested.remove(&index).is_none() {
            assert!(matches!(result, Err(Error::PinnedSessionFenced { .. })));
            self.check();
            reach.mark("unsolicited fail refused");
            return;
        }
        result.unwrap();
        if matches!(self.model.worker, Worker::Waiting) {
            let others = !self.model.requested.is_empty();
            self.lose_worker(reach);
            if others {
                reach.mark("failure fenced other waiters");
            }
            reach.mark("failed start backs off");
        } else {
            self.check();
            reach.mark("failed join preserves ready");
        }
    }

    fn lose_worker(&mut self, reach: &mut ReachTracker) {
        let id = self.home.profile_id;
        let epoch = self.model.epoch();
        let waiting = std::mem::take(&mut self.model.requested);
        self.model.lose_worker(self.clock.now_ms());
        self.check();
        for (index, mode) in waiting {
            let mut stale = self.boot.clone();
            stale.mode = mode;
            stale.epoch = epoch;
            assert!(matches!(
                self.owner.confirm_session(&self.sessions[index], &stale),
                Err(Error::PinnedSessionFenced { .. })
            ));
            assert!(matches!(
                self.owner.fail_session(&self.sessions[index], id, epoch),
                Err(Error::PinnedSessionFenced { .. })
            ));
            self.check();
            reach.mark("late completion fenced");
        }
    }

    fn crash(&mut self, reach: &mut ReachTracker) {
        let result = self
            .owner
            .on_door_crashed(self.home.profile_id, self.model.epoch());
        if matches!(self.model.worker, Worker::CoolingUntil(_)) {
            assert!(result.is_err());
            self.check();
            reach.mark("duplicate crash refused");
            return;
        }
        result.unwrap();
        let waiting = !self.model.requested.is_empty();
        let live = !self.model.acknowledged.is_empty();
        self.lose_worker(reach);
        if waiting {
            reach.mark("crash fenced starting");
        }
        if live {
            reach.mark("crash fenced live");
        }
    }

    /// A restarted Host remembers durable pins but has no worker or pending requests.
    fn restart_host(&mut self, index: usize, confirmed: bool, reach: &mut ReachTracker) {
        self.owner = AntigravityDoorLifecycleOwner::new(self.clock.clone(), Duration::from_secs(1));
        self.model.worker = Worker::Stopped;
        self.model.generation = 0;
        self.model.requested.clear();
        self.model.acknowledged.clear();
        assert_eq!(self.owner.door_state(self.home.profile_id), None);
        self.prepare(index, self.model.known.contains(&index), reach);
        if confirmed {
            self.confirm(index, VALID_CONFIRMATION, reach);
        }
        let id = self.home.profile_id;
        let epoch = self.model.epoch();
        self.owner.begin_stop(id, epoch).unwrap();
        assert_eq!(
            self.owner.door_state(id),
            Some(RuntimeState::Stopping { epoch })
        );
        assert!(
            self.owner
                .validate_warm_dispatch(&self.sessions[index], id)
                .is_err()
        );
        assert!(matches!(
            self.owner.prepare_session_door(
                &self.home,
                &self.sessions[index],
                &self.restore(index)
            ),
            Err(Error::DoorUnavailable)
        ));
        reach.mark(if confirmed {
            "stop fences live pin"
        } else {
            "stop fences waiting pin"
        });
        self.owner.finish_stop(id, epoch).unwrap();
        self.model.worker = Worker::Stopped;
        self.model.requested.clear();
        self.model.acknowledged.clear();
        self.check();
        self.prepare(index, true, reach);
        self.confirm(index, VALID_CONFIRMATION, reach);
    }
}

fn history(case: &hegel::TestCase, mut run: History, reach: &mut ReachTracker) {
    run.check_startup(case, reach);
    for _ in 0..case.draw(gs::integers::<u8>().min_value(16).max_value(48)) {
        let index = usize::from(case.draw(gs::integers::<u8>().max_value(2)));
        match case.draw(gs::integers::<u8>().max_value(12)) {
            0..=3 => run.prepare(index, case.draw(gs::booleans()), reach),
            4..=6 => run.confirm(index, case.draw(gs::integers::<u8>().max_value(9)), reach),
            7 => run.fail(index, reach),
            8 => run.crash(reach),
            9 => run.reject_bad_entry(index, reach),
            10 => {
                if run.model.requested.contains_key(&index) {
                    assert!(matches!(
                        run.owner.fail_session(
                            &run.sessions[index],
                            run.home.profile_id,
                            DoorEpoch::initial()
                        ),
                        Err(Error::PinnedSessionFenced { .. })
                    ));
                    run.check();
                    reach.mark("stale failure refused");
                }
            }
            _ => {
                let step = case.draw(gs::integers::<u64>().min_value(1).max_value(2000));
                run.clock.advance(Duration::from_millis(step)).unwrap();
                run.check();
            }
        }
    }
    run.check();
    let index = usize::from(case.draw(gs::integers::<u8>().max_value(2)));
    run.restart_host(index, case.draw(gs::booleans()), reach);
    reach.mark("history");
}

#[test]
fn two_phase_session_and_boot_histories_match_the_dispatch_ledger() {
    let mut reach = ReachTracker::new(&[
        "history",
        "boot prepared",
        "boot restore refused",
        "boot home refused",
        "boot stale epoch refused",
        "boot confirmed without pin",
        "failed boot fenced",
        "create on pinned refused",
        "restore on starting refused",
        "restore on live refused",
        "backoff enforced",
        "restart after backoff",
        "join ready",
        "join starting",
        "create prepared",
        "cold restore prepared",
        "fenced session restored",
        "prepared denies prompt and warm",
        "wrong restore session refused at entry",
        "wrong pinned profile refused",
        "moved home refused",
        "unsolicited confirm refused",
        "stale confirm refused",
        "wrong home refused",
        "restore for create refused",
        "create for restore refused",
        "wrong restore session refused at confirm",
        "confirmed on ready",
        "confirmed new worker",
        "create dispatches",
        "restore dispatches",
        "unsolicited fail refused",
        "failure fenced other waiters",
        "failed start backs off",
        "failed join preserves ready",
        "late completion fenced",
        "duplicate crash refused",
        "crash fenced starting",
        "crash fenced live",
        "stale failure refused",
        "session opens first worker",
        "session restarts stopped worker",
        "stop fences live pin",
        "stop fences waiting pin",
    ]);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut completed = 0;
    hegel::Hegel::new(|case| {
        let seed = case.draw(gs::integers::<u8>().max_value(200));
        history(&case, runtime.block_on(History::new(seed)), &mut reach);
        completed += 1;
    })
    .settings(hegel::Settings::new().test_cases(300).seed(Some(SEED)))
    .run();
    eprintln!("seed={SEED:#x}, {completed} histories: {reach:?}");
    assert!(completed >= 300);
    reach.assert_all_reached();
}
