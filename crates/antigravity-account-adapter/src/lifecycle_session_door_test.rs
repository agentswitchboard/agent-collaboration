//! Sessions of one account against an independent ledger: a session dispatches only once
//! its load on the ready worker is confirmed, everything on a worker is fenced when that
//! worker ends, and only a new load on the same account brings a session back.
use super::*;
use crate::{
    launch_spec::{AntigravityCredentialSource, build_launch_spec},
    test_fixtures::manual_clock,
};
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use std::path::PathBuf;

const SESSIONS: usize = 3;
const BACKOFF_MS: u64 = 50;

/// The door epoch reached after `value` spawns.
fn epoch_at(value: u64) -> DoorEpoch {
    (0..value).fold(DoorEpoch::initial(), |epoch, _| epoch.next().unwrap())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Worker {
    Stopped,
    Starting,
    Ready,
    CoolingUntil(i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pin {
    Loading,
    Live,
    Fenced,
}

struct Run {
    owner: AntigravityDoorLifecycleOwner,
    clock: Arc<router_clock::ManualClock>,
    home: AntigravityProfileHome,
    sessions: [SessionRef; SESSIONS],
    worker: Worker,
    epoch: u64,
    pins: [Option<Pin>; SESSIONS],
}

impl Run {
    fn now_ms(&self) -> i64 {
        router_clock::RuntimeClock::utc_now(self.clock.as_ref()).timestamp_millis()
    }

    /// Every dispatch answer, the door and the list of active sessions match the ledger.
    fn check(&self) {
        let id = self.home.profile_id;
        let mut active = Vec::new();
        for (session, pin) in self.sessions.iter().zip(self.pins) {
            let live = pin == Some(Pin::Live);
            assert_eq!(self.owner.validate_warm_dispatch(session, id).is_ok(), live);
            for epoch in 0..=self.epoch {
                let answer = self
                    .owner
                    .validate_prompt_dispatch(session, id, epoch_at(epoch));
                assert_eq!(answer.is_ok(), live && epoch == self.epoch, "{pin:?}");
            }
            if matches!(pin, Some(Pin::Loading | Pin::Live)) {
                active.push(session.clone());
            }
        }
        active.sort();
        assert_eq!(self.owner.active_sessions(), active);
        let epoch = epoch_at(self.epoch);
        let expected = match self.worker {
            Worker::Stopped => RuntimeState::Stopped { last_epoch: epoch },
            Worker::Starting => RuntimeState::Starting { epoch },
            Worker::Ready => RuntimeState::Ready { epoch },
            Worker::CoolingUntil(backoff_until_ms) => RuntimeState::Unhealthy {
                last_epoch: epoch,
                backoff_until_ms,
            },
        };
        let state = self.owner.door_state(id);
        assert_eq!(state.unwrap_or_else(RuntimeState::initial), expected);
    }

    fn start(&mut self, reach: &mut ReachTracker) {
        let started = self.owner.begin_door_start(&self.home);
        let label = match self.worker {
            Worker::Starting | Worker::Ready => {
                assert!(started.is_err());
                "a second start refused"
            }
            Worker::CoolingUntil(until) if self.now_ms() < until => {
                assert!(started.is_err());
                "a start in the pause refused"
            }
            Worker::Stopped | Worker::CoolingUntil(_) => {
                self.epoch += 1;
                assert_eq!(started.unwrap(), epoch_at(self.epoch));
                self.worker = Worker::Starting;
                "a new epoch starts"
            }
        };
        reach.mark(label);
    }

    fn confirm_worker(&mut self, reach: &mut ReachTracker) {
        if self.worker != Worker::Starting {
            return;
        }
        let spec = build_launch_spec(
            &self.home,
            epoch_at(self.epoch),
            LaunchMode::Create,
            AntigravityCredentialSource::OAuth,
        )
        .unwrap();
        self.owner.confirm_startup(&spec).unwrap();
        self.worker = Worker::Ready;
        reach.mark("the worker is ready");
    }

    /// The worker ends, by a crash or a planned stop: what it held is fenced.
    fn end_worker(&mut self, crash: bool, reach: &mut ReachTracker) {
        let id = self.home.profile_id;
        let epoch = epoch_at(self.epoch);
        let ended = if crash {
            self.owner.on_door_crashed(id, epoch)
        } else {
            self.owner.stop_door(id, epoch)
        };
        if !matches!(self.worker, Worker::Starting | Worker::Ready) {
            assert!(ended.is_err());
            reach.mark("a worker ends once");
            return;
        }
        ended.unwrap();
        self.worker = if crash {
            Worker::CoolingUntil(self.now_ms() + i64::try_from(BACKOFF_MS).unwrap())
        } else {
            Worker::Stopped
        };
        for pin in self.pins.iter_mut().flatten() {
            reach.mark(match (*pin, crash) {
                (Pin::Loading, true) => "a crash fences a load",
                (Pin::Live, true) => "a crash fences a live session",
                (Pin::Loading, false) => "a stop fences a load",
                (Pin::Live, false) => "a stop fences a live session",
                (Pin::Fenced, _) => "a fenced session stays fenced",
            });
            *pin = Pin::Fenced;
        }
    }

    fn begin_load(&mut self, index: usize, stale: bool, reach: &mut ReachTracker) {
        let session = &self.sessions[index];
        let id = self.home.profile_id;
        if stale {
            let stale = epoch_at(self.epoch + 1);
            assert!(self.owner.begin_load(session, id, stale).is_err());
            reach.mark("a load on another epoch refused");
            return;
        }
        let begun = self.owner.begin_load(session, id, epoch_at(self.epoch));
        let label = match (self.worker, self.pins[index]) {
            (Worker::Stopped | Worker::Starting | Worker::CoolingUntil(_), _) => {
                assert!(begun.is_err());
                reach.mark("a load without a ready worker refused");
                return;
            }
            (Worker::Ready, Some(Pin::Loading)) => "a load over a load refused",
            (Worker::Ready, Some(Pin::Live)) => "a load over a live session refused",
            (Worker::Ready, None) => "a session unknown here loads",
            (Worker::Ready, Some(Pin::Fenced)) => "a fenced session loads",
        };
        if matches!(self.pins[index], None | Some(Pin::Fenced)) {
            begun.unwrap();
            self.pins[index] = Some(Pin::Loading);
        } else {
            assert!(matches!(begun, Err(Error::PinnedSessionFenced { .. })));
        }
        reach.mark(label);
    }

    fn finish_load(&mut self, index: usize, loaded: bool, stale: bool, reach: &mut ReachTracker) {
        let session = &self.sessions[index];
        let id = self.home.profile_id;
        let epoch = epoch_at(if stale { self.epoch + 1 } else { self.epoch });
        let finished = if loaded {
            self.owner.confirm_load(session, id, epoch)
        } else {
            self.owner.fail_load(session, id, epoch)
        };
        if stale || self.pins[index] != Some(Pin::Loading) {
            assert!(finished.is_err());
            reach.mark(if stale {
                "an answer for another epoch refused"
            } else {
                "an answer without a load refused"
            });
            return;
        }
        finished.unwrap();
        let (pin, label) = if loaded {
            (Pin::Live, "a loaded session dispatches")
        } else {
            (Pin::Fenced, "a failed load can be tried again")
        };
        self.pins[index] = Some(pin);
        reach.mark(label);
    }

    fn close(&mut self, index: usize, reach: &mut ReachTracker) {
        self.owner.close_session(&self.sessions[index]);
        if self.pins[index].take().is_some() {
            reach.mark("a closed session is forgotten");
        }
    }
}

fn history(case: &hegel::TestCase, reach: &mut ReachTracker) {
    let seed = case.draw(gs::integers::<u8>().max_value(200));
    let profile_id = AccountProfileId::new_v7(1, [seed; 10]);
    let folder = PathBuf::from("/state/accounts/antigravity").join(String::from(profile_id));
    let app_data_dir = folder.join("gemini/app-data");
    let home = AntigravityProfileHome {
        profile_id,
        skill_roots: vec![app_data_dir.join("skills")],
        gemini_dir: folder.join("gemini"),
        app_data_dir,
        home: folder,
    };
    let clock = manual_clock();
    let mut run = Run {
        owner: AntigravityDoorLifecycleOwner::new(clock.clone(), Duration::from_millis(BACKOFF_MS)),
        clock,
        home,
        sessions: std::array::from_fn(|index| SessionRef {
            machine_id: String::from(profile_id).parse().unwrap(),
            session_id: format!("session-{index}").parse().unwrap(),
        }),
        worker: Worker::Stopped,
        epoch: 0,
        pins: [None; SESSIONS],
    };
    for _ in 0..case.draw(gs::integers::<u8>().min_value(12).max_value(40)) {
        let index = usize::from(case.draw(gs::integers::<u8>().max_value(2)));
        let rarely = case.draw(gs::integers::<u8>().max_value(7)) == 0;
        match case.draw(gs::integers::<u8>().max_value(13)) {
            0 | 1 => run.start(reach),
            2 | 3 => run.confirm_worker(reach),
            4..=6 => run.begin_load(index, rarely, reach),
            7..=9 => run.finish_load(index, case.draw(gs::booleans()), rarely, reach),
            10 => run.end_worker(case.draw(gs::booleans()), reach),
            11 => run.close(index, reach),
            _ => {
                let step = case.draw(gs::integers::<u64>().min_value(1).max_value(BACKOFF_MS));
                run.clock.advance(Duration::from_millis(step)).unwrap();
            }
        }
        run.check();
    }
    reach.mark("history");
}

#[test]
fn generated_loads_match_the_ledger_of_one_account() {
    let mut reach = ReachTracker::new(&[
        "history",
        "a new epoch starts",
        "a second start refused",
        "a start in the pause refused",
        "the worker is ready",
        "a worker ends once",
        "a crash fences a load",
        "a crash fences a live session",
        "a stop fences a load",
        "a stop fences a live session",
        "a fenced session stays fenced",
        "a load on another epoch refused",
        "a load without a ready worker refused",
        "a load over a load refused",
        "a load over a live session refused",
        "a session unknown here loads",
        "a fenced session loads",
        "an answer for another epoch refused",
        "an answer without a load refused",
        "a loaded session dispatches",
        "a failed load can be tried again",
        "a closed session is forgotten",
    ]);
    hegel::Hegel::new(|case| history(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(1_500))
        .run();
    reach.assert_all_reached();
}
