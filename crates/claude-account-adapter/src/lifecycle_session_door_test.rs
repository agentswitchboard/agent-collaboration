//! Two-phase session doors against an independent model: a prepared session never
//! dispatches before its worker confirms, a failed start fences every session that
//! waited on it, and only a restore brings a fenced session back.
use super::*;
use crate::{ClaudeCredentialSource, launch_spec::build_launch_spec, test_fixtures::manual_clock};
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use router_clock::ClockNow as _;
use std::path::PathBuf;

const SESSIONS: usize = 3;
const BACKOFF_MS: u64 = 50;

/// The door epoch reached after `value` spawns.
fn epoch_at(value: u64) -> DoorEpoch {
    (0..value).fold(DoorEpoch::initial(), |epoch, _| epoch.next().unwrap())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModelDoor {
    Stopped,
    Starting(u64),
    Ready(u64),
    Unhealthy { epoch: u64, until_ms: i64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModelPin {
    Starting(u64),
    Live(u64),
    NeedsRestore,
}

struct Model {
    door: ModelDoor,
    last_epoch: u64,
    pins: [Option<ModelPin>; SESSIONS],
}

impl Model {
    fn fence(&mut self, epoch: u64) {
        for pin in self.pins.iter_mut().flatten() {
            if *pin == ModelPin::Starting(epoch) || *pin == ModelPin::Live(epoch) {
                *pin = ModelPin::NeedsRestore;
            }
        }
    }

    fn may_dispatch(&self, index: usize) -> Option<u64> {
        match (self.pins[index], self.door) {
            (Some(ModelPin::Live(pinned)), ModelDoor::Ready(ready)) if pinned == ready => {
                Some(ready)
            }
            (
                Some(ModelPin::Starting(_) | ModelPin::Live(_) | ModelPin::NeedsRestore) | None,
                ModelDoor::Stopped
                | ModelDoor::Starting(_)
                | ModelDoor::Ready(_)
                | ModelDoor::Unhealthy { .. },
            ) => None,
        }
    }
}

struct Run {
    owner: ClaudeDoorLifecycleOwner,
    clock: Arc<router_clock::ManualClock>,
    home: ClaudeProfileHome,
    sessions: Vec<SessionRef>,
    modes: [LaunchMode; SESSIONS],
    model: Model,
}

impl Run {
    fn now_ms(&self) -> i64 {
        self.clock.utc_now().timestamp_millis()
    }

    fn spec(&self, epoch: u64, mode: LaunchMode) -> ClaudeLaunchSpec {
        build_launch_spec(
            &self.home,
            epoch_at(epoch),
            mode,
            ClaudeCredentialSource::PersonalLogin,
            Vec::new(),
        )
        .unwrap()
    }

    /// Every session's dispatch answer, and the door's, match the model.
    fn check(&self) {
        let id = self.home.profile_id;
        for (index, session) in self.sessions.iter().enumerate() {
            for epoch in 1..=self.model.last_epoch.max(1) {
                let allowed = self.model.may_dispatch(index) == Some(epoch);
                assert_eq!(
                    self.owner
                        .validate_prompt_dispatch(session, id, epoch_at(epoch))
                        .is_ok(),
                    allowed,
                    "session {index} epoch {epoch} model {:?}",
                    self.model.pins
                );
            }
        }
        let state = self
            .owner
            .door_state(id)
            .unwrap_or_else(RuntimeState::initial);
        let expected = match self.model.door {
            ModelDoor::Stopped => RuntimeState::initial(),
            ModelDoor::Starting(epoch) => RuntimeState::Starting {
                epoch: epoch_at(epoch),
            },
            ModelDoor::Ready(epoch) => RuntimeState::Ready {
                epoch: epoch_at(epoch),
            },
            ModelDoor::Unhealthy { epoch, until_ms } => RuntimeState::Unhealthy {
                last_epoch: epoch_at(epoch),
                backoff_until_ms: until_ms,
            },
        };
        assert_eq!(state, expected);
    }

    fn prepare(&mut self, index: usize, restore: bool, reach: &mut ReachTracker) {
        let session = self.sessions[index].clone();
        let mode = if restore {
            LaunchMode::RestorePinned {
                session: session.clone(),
            }
        } else {
            LaunchMode::Create
        };
        let result = self.owner.prepare_session_door(&self.home, &session, &mode);
        let entry = match (restore, self.model.pins[index]) {
            (false, None) | (true, None | Some(ModelPin::NeedsRestore)) => true,
            (false, Some(_)) | (true, Some(ModelPin::Starting(_) | ModelPin::Live(_))) => false,
        };
        if !entry {
            assert!(matches!(result, Err(Error::PinnedSessionFenced { .. })));
            reach.mark(if restore {
                "restore over a starting or live pin refused"
            } else {
                "create on a known session refused"
            });
            return;
        }
        let now_ms = self.now_ms();
        let (epoch, joined) = match self.model.door {
            ModelDoor::Starting(epoch) => (epoch, "prepare joins a starting door"),
            ModelDoor::Ready(epoch) => (epoch, "prepare joins a ready door"),
            ModelDoor::Unhealthy { until_ms, .. } if now_ms < until_ms => {
                assert!(matches!(result, Err(Error::DoorUnavailable)));
                reach.mark("backoff refuses prepare");
                return;
            }
            ModelDoor::Stopped | ModelDoor::Unhealthy { .. } => {
                self.model.last_epoch += 1;
                self.model.door = ModelDoor::Starting(self.model.last_epoch);
                (self.model.last_epoch, "prepare starts a new epoch")
            }
        };
        assert_eq!(result.unwrap(), epoch_at(epoch));
        self.model.pins[index] = Some(ModelPin::Starting(epoch));
        self.modes[index] = mode;
        self.check();
        reach.mark(joined);
        if restore {
            reach.mark("restore prepared");
        }
        reach.mark("starting session refuses dispatch");
    }

    fn confirm(&mut self, index: usize, fault: u8, reach: &mut ReachTracker) {
        let Some(ModelPin::Starting(epoch)) = self.model.pins[index] else {
            let epoch = self.model.last_epoch.max(1);
            let spec = self.spec(epoch, self.modes[index].clone());
            assert!(
                self.owner
                    .confirm_door_ready(&self.sessions[index], &spec)
                    .is_err()
            );
            reach.mark("confirm without a starting pin refused");
            return;
        };
        let session = self.sessions[index].clone();
        let other = self.sessions[(index + 1) % SESSIONS].clone();
        let restoring = matches!(self.modes[index], LaunchMode::RestorePinned { .. });
        let substitute = match (fault, restoring) {
            (0, _) => None,
            (1, _) => Some((
                self.spec(epoch + 1, self.modes[index].clone()),
                "stale confirm refused",
            )),
            (2, true) => Some((
                self.spec(epoch, LaunchMode::Create),
                "create spec refused for a pending restore",
            )),
            (2 | 3, false) => Some((
                self.spec(
                    epoch,
                    LaunchMode::RestorePinned {
                        session: session.clone(),
                    },
                ),
                "restore spec refused for a pending create",
            )),
            (_, true) => Some((
                self.spec(epoch, LaunchMode::RestorePinned { session: other }),
                "restore spec for another session refused",
            )),
            (_, false) => None,
        };
        if let Some((spec, label)) = substitute {
            assert!(
                self.owner.confirm_door_ready(&session, &spec).is_err(),
                "{label}"
            );
            self.check();
            reach.mark(label);
            return;
        }
        let spec = self.spec(epoch, self.modes[index].clone());
        let handle = self
            .owner
            .confirm_door_ready(&self.sessions[index], &spec)
            .unwrap();
        let readied = match self.model.door {
            ModelDoor::Starting(_) => "confirm readies the door",
            ModelDoor::Ready(_) | ModelDoor::Stopped | ModelDoor::Unhealthy { .. } => {
                "confirm joins a ready door"
            }
        };
        self.model.door = ModelDoor::Ready(epoch);
        self.model.pins[index] = Some(ModelPin::Live(epoch));
        assert!(handle.is_alive());
        self.check();
        reach.mark(readied);
    }

    fn fail(&mut self, index: usize, reach: &mut ReachTracker) {
        let id = self.home.profile_id;
        let Some(ModelPin::Starting(epoch)) = self.model.pins[index] else {
            let epoch = epoch_at(self.model.last_epoch.max(1));
            assert!(
                self.owner
                    .fail_door_start(&self.sessions[index], id, epoch)
                    .is_err()
            );
            return;
        };
        self.owner
            .fail_door_start(&self.sessions[index], id, epoch_at(epoch))
            .unwrap();
        let failed = if self.model.door == ModelDoor::Starting(epoch) {
            let until_ms = self.now_ms() + i64::try_from(BACKOFF_MS).unwrap();
            self.model.door = ModelDoor::Unhealthy { epoch, until_ms };
            self.model.fence(epoch);
            "failed start fences its waiters"
        } else {
            "failed session keeps a ready door"
        };
        self.model.pins[index] = Some(ModelPin::NeedsRestore);
        self.check();
        reach.mark(failed);
    }

    fn crash(&mut self, reach: &mut ReachTracker) {
        let id = self.home.profile_id;
        match self.model.door {
            ModelDoor::Starting(epoch) | ModelDoor::Ready(epoch) => {
                self.owner.on_door_crashed(id, epoch_at(epoch)).unwrap();
                let fences_starting = self.model.pins.contains(&Some(ModelPin::Starting(epoch)));
                let until_ms = self.now_ms() + i64::try_from(BACKOFF_MS).unwrap();
                self.model.door = ModelDoor::Unhealthy { epoch, until_ms };
                self.model.fence(epoch);
                self.check();
                if fences_starting {
                    reach.mark("crash fences a starting session");
                }
            }
            ModelDoor::Stopped | ModelDoor::Unhealthy { .. } => {}
        }
    }
}

fn history(case: &hegel::TestCase, reach: &mut ReachTracker) {
    let seed = case.draw(gs::integers::<u8>().max_value(200));
    let profile_id = AccountProfileId::new_v7(1, [seed; 10]);
    let config_dir = PathBuf::from("/state/accounts/claude")
        .join(String::from(profile_id))
        .join("config");
    let home = ClaudeProfileHome {
        profile_id,
        skill_roots: vec![config_dir.join("skills"), config_dir.join("plugins")],
        config_dir,
    };
    let clock = manual_clock();
    let sessions = (0..SESSIONS)
        .map(|index| SessionRef {
            machine_id: String::from(profile_id).parse().unwrap(),
            session_id: format!("session-{index}").parse().unwrap(),
        })
        .collect();
    let mut run = Run {
        owner: ClaudeDoorLifecycleOwner::new(clock.clone(), Duration::from_millis(BACKOFF_MS)),
        clock,
        home,
        sessions,
        modes: [LaunchMode::Create, LaunchMode::Create, LaunchMode::Create],
        model: Model {
            door: ModelDoor::Stopped,
            last_epoch: 0,
            pins: [None; SESSIONS],
        },
    };
    for _ in 0..case.draw(gs::integers::<u8>().min_value(4).max_value(24)) {
        let index = usize::from(case.draw(gs::integers::<u8>().max_value(2)));
        match case.draw(gs::integers::<u8>().max_value(6)) {
            0 | 1 => run.prepare(index, case.draw(gs::booleans()), reach),
            2 | 3 => run.confirm(
                index,
                case.draw(gs::integers::<u8>().max_value(6))
                    .saturating_sub(3),
                reach,
            ),
            4 => run.fail(index, reach),
            5 => run.crash(reach),
            6.. => {
                let step = case.draw(gs::integers::<u64>().min_value(1).max_value(BACKOFF_MS));
                run.clock.advance(Duration::from_millis(step)).unwrap();
            }
        }
        run.check();
    }
    reach.mark("history");
}

#[test]
fn prepared_sessions_never_dispatch_before_their_worker_confirms() {
    let mut reach = ReachTracker::new(&[
        "history",
        "prepare starts a new epoch",
        "prepare joins a starting door",
        "prepare joins a ready door",
        "starting session refuses dispatch",
        "confirm readies the door",
        "confirm joins a ready door",
        "stale confirm refused",
        "create spec refused for a pending restore",
        "restore spec refused for a pending create",
        "restore spec for another session refused",
        "confirm without a starting pin refused",
        "failed start fences its waiters",
        "failed session keeps a ready door",
        "crash fences a starting session",
        "backoff refuses prepare",
        "restore prepared",
        "create on a known session refused",
        "restore over a starting or live pin refused",
    ]);
    hegel::Hegel::new(|case| history(&case, &mut reach))
        // The rarest label needs several ordered steps: 300 histories missed one in 4% of runs.
        .settings(hegel::Settings::new().test_cases(1_500))
        .run();
    reach.assert_all_reached();
}
