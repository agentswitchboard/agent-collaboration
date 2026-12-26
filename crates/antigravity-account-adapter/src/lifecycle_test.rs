use super::*;
use crate::{
    launch_spec::{AntigravityCredentialSource, build_launch_spec},
    test_fixtures::manual_clock,
};
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use std::path::PathBuf;

fn home(seed: u8) -> AntigravityProfileHome {
    let profile_id = AccountProfileId::new_v7(1, [seed; 10]);
    let home = PathBuf::from("/state/accounts/antigravity").join(String::from(profile_id));
    let app_data_dir = home.join("gemini/app-data");
    AntigravityProfileHome {
        profile_id,
        skill_roots: vec![
            app_data_dir.join("skills"),
            home.join("gemini/config/skills"),
            home.join("gemini/config/plugins"),
        ],
        gemini_dir: home.join("gemini"),
        app_data_dir,
        home,
    }
}

fn session(home: &AntigravityProfileHome, name: &str) -> SessionRef {
    SessionRef {
        machine_id: String::from(home.profile_id).parse().unwrap(),
        session_id: name.parse().unwrap(),
    }
}

fn build(
    home: &AntigravityProfileHome,
    epoch: DoorEpoch,
    mode: LaunchMode,
) -> AntigravityLaunchSpec {
    build_launch_spec(home, epoch, mode, AntigravityCredentialSource::OAuth).unwrap()
}

/// An independent model: a pin is usable only in the generation where a load on the ready
/// worker was last confirmed, and only while that generation is ready.
#[derive(Default)]
struct PinModel {
    generation: u64,
    pinned_generation: Option<u64>,
    handles: Vec<AntigravityEpochLivenessHandle>,
}

impl PinModel {
    fn check(
        &self,
        owner: &AntigravityDoorLifecycleOwner,
        session: &SessionRef,
        id: AccountProfileId,
        ready: bool,
    ) {
        for handle in &self.handles {
            let epoch = handle.expected_epoch();
            let live = ready && epoch.value() == self.generation;
            assert_eq!(handle.is_alive(), live);
            let allowed = live && self.pinned_generation == Some(self.generation);
            assert_eq!(
                owner.validate_prompt_dispatch(session, id, epoch).is_ok(),
                allowed
            );
        }
    }
}

/// Load the session on the ready worker, as the managed pool does.
fn load(
    owner: &mut AntigravityDoorLifecycleOwner,
    session: &SessionRef,
    id: AccountProfileId,
    epoch: DoorEpoch,
) {
    owner.begin_load(session, id, epoch).unwrap();
    assert!(owner.validate_prompt_dispatch(session, id, epoch).is_err());
    owner.confirm_load(session, id, epoch).unwrap();
}

struct Sibling {
    home: AntigravityProfileHome,
    session: SessionRef,
    epoch: DoorEpoch,
}

impl Sibling {
    fn assert_live(&self, owner: &AntigravityDoorLifecycleOwner) {
        owner
            .validate_prompt_dispatch(&self.session, self.home.profile_id, self.epoch)
            .unwrap();
    }
}

fn observe_state(
    owner: &AntigravityDoorLifecycleOwner,
    id: AccountProfileId,
    reach: &mut ReachTracker,
    expected: &str,
) {
    let actual = match owner.door_state(id).unwrap() {
        RuntimeState::Stopped { .. } => "stopped",
        RuntimeState::Starting { .. } => "starting",
        RuntimeState::Ready { .. } => "ready",
        RuntimeState::Unhealthy { .. } => "unhealthy",
        RuntimeState::Stopping { .. } => "stopping",
    };
    assert_eq!(actual, expected);
    reach.mark(actual);
}

struct Restore<'a> {
    owner: &'a mut AntigravityDoorLifecycleOwner,
    session: &'a SessionRef,
    home: &'a AntigravityProfileHome,
    epoch: DoorEpoch,
    previous: DoorEpoch,
}

/// Only the specification this very start was given confirms it.
fn check_wrong_confirmation(
    case: &hegel::TestCase,
    r: &mut Restore<'_>,
    sibling: &Sibling,
    reach: &mut ReachTracker,
) {
    let mut spec = build(r.home, r.epoch, LaunchMode::Create);
    let label = match case.draw(gs::integers::<u8>().max_value(5)) {
        0 => {
            spec.epoch = r.previous;
            "stale confirmation"
        }
        1 => {
            spec.mode = LaunchMode::RestorePinned {
                session: r.session.clone(),
            };
            "wrong mode"
        }
        2 => {
            spec.profile_home = sibling.home.home.clone();
            "moved home"
        }
        3 => {
            spec.arguments.clear();
            "dropped home"
        }
        4 => {
            spec.arguments[4] = "../sibling".to_owned();
            "unpinned token storage"
        }
        _ => {
            spec.arguments[2] = sibling.home.gemini_dir.to_string_lossy().into_owned();
            "redirected gemini directory"
        }
    };
    assert!(r.owner.confirm_startup(&spec).is_err(), "{label}");
    reach.mark(label);
}

fn check_wrong_profile(r: &mut Restore<'_>, sibling: &Sibling, reach: &mut ReachTracker) {
    let wrong = sibling.home.profile_id;
    let load = r.owner.begin_load(r.session, wrong, sibling.epoch);
    assert!(
        matches!(load, Err(Error::PinnedProfileMismatch { pinned, requested, .. })
        if pinned == r.home.profile_id && requested == wrong)
    );
    assert!(
        r.owner
            .validate_prompt_dispatch(r.session, wrong, sibling.epoch)
            .is_err()
    );
    sibling.assert_live(r.owner);
    reach.mark("wrong profile load refused");
}

struct History<'a> {
    owner: AntigravityDoorLifecycleOwner,
    clock: Arc<router_clock::ManualClock>,
    primary: AntigravityProfileHome,
    sibling: Sibling,
    session: SessionRef,
    model: PinModel,
    backoff: u64,
    reach: &'a mut ReachTracker,
}

impl History<'_> {
    fn ready_generation(&mut self, case: &hegel::TestCase, epoch: DoorEpoch, previous: DoorEpoch) {
        let id = self.primary.profile_id;
        let handle = self.owner.confirm_door_ready(id, epoch).unwrap();
        assert_eq!(handle.expected_epoch(), epoch);
        self.model.handles.push(handle);
        observe_state(&self.owner, id, self.reach, "ready");
        assert!(self.owner.on_door_crashed(id, previous).is_err());
        self.model.check(&self.owner, &self.session, id, true);
        if self.model.pinned_generation.is_none() {
            load(&mut self.owner, &self.session, id, epoch);
            self.model.pinned_generation = Some(self.model.generation);
            self.model.check(&self.owner, &self.session, id, true);
            self.reach.mark("first load");
            return;
        }
        assert!(
            self.owner
                .validate_prompt_dispatch(&self.session, id, epoch)
                .is_err()
        );
        self.reach.mark("prompt before the load refused");
        let mut restore = Restore {
            owner: &mut self.owner,
            session: &self.session,
            home: &self.primary,
            epoch,
            previous,
        };
        check_wrong_profile(&mut restore, &self.sibling, self.reach);
        if case.draw(gs::booleans()) {
            load(&mut self.owner, &self.session, id, epoch);
            self.model.pinned_generation = Some(self.model.generation);
            self.model.check(&self.owner, &self.session, id, true);
            self.owner
                .validate_prompt_dispatch(&self.session, id, epoch)
                .unwrap();
            self.reach.mark("load then dispatch");
        } else if case.draw(gs::booleans()) {
            self.owner.begin_load(&self.session, id, epoch).unwrap();
            self.owner.fail_load(&self.session, id, epoch).unwrap();
            self.model.check(&self.owner, &self.session, id, true);
            self.reach.mark("load failed");
        } else {
            self.model.check(&self.owner, &self.session, id, true);
            self.reach.mark("defer");
        }
    }

    fn crash(&mut self, case: &hegel::TestCase, epoch: DoorEpoch, ready: bool) {
        let id = self.primary.profile_id;
        let was_live = ready && self.model.pinned_generation == Some(self.model.generation);
        if ready {
            assert!(self.owner.fail_door_start(id, epoch).is_err());
            self.owner.on_door_crashed(id, epoch).unwrap();
        } else {
            self.owner.fail_door_start(id, epoch).unwrap();
            assert!(self.owner.confirm_door_ready(id, epoch).is_err());
        }
        observe_state(&self.owner, id, self.reach, "unhealthy");
        self.model.check(&self.owner, &self.session, id, false);
        if let Some(handle) = self.model.handles.last().filter(|_| ready) {
            assert!(!handle.is_alive());
            self.reach.mark("liveness cleared");
        }
        if was_live {
            assert!(
                self.owner
                    .validate_prompt_dispatch(&self.session, id, epoch)
                    .is_err()
            );
            self.reach.mark("stale epoch prompt refused");
        }
        self.sibling.assert_live(&self.owner);
        self.reach.mark("sibling unaffected");
        self.reach.mark(if ready {
            "crash ready"
        } else {
            "crash starting"
        });
        self.clock
            .advance(Duration::from_millis(self.backoff - 1))
            .unwrap();
        assert!(self.owner.begin_door_start(&self.primary).is_err());
        self.reach.mark("backoff refused");
        self.clock
            .advance(Duration::from_millis(
                case.draw(gs::integers::<u64>().min_value(1).max_value(100)),
            ))
            .unwrap();
    }

    fn stop(&mut self, epoch: DoorEpoch, ready: bool) {
        let id = self.primary.profile_id;
        self.owner.begin_stop(id, epoch).unwrap();
        observe_state(&self.owner, id, self.reach, "stopping");
        self.model.check(&self.owner, &self.session, id, false);
        assert!(
            self.owner
                .validate_prompt_dispatch(&self.session, id, epoch)
                .is_err()
        );
        self.owner.finish_stop(id, epoch).unwrap();
        observe_state(&self.owner, id, self.reach, "stopped");
        assert!(self.owner.stop_door(id, epoch).is_err());
        self.sibling.assert_live(&self.owner);
        self.reach
            .mark(if ready { "stop ready" } else { "stop starting" });
    }

    fn generation(&mut self, case: &hegel::TestCase, previous: DoorEpoch) -> DoorEpoch {
        let id = self.primary.profile_id;
        if self.model.generation > 0 {
            let mut moved = self.primary.clone();
            moved.home = self.sibling.home.home.clone();
            assert!(matches!(
                self.owner.begin_door_start(&moved),
                Err(Error::InvalidProfileDirectory { .. })
            ));
            self.reach.mark("moved home refused");
        }
        let epoch = self.owner.begin_door_start(&self.primary).unwrap();
        self.model.generation += 1;
        assert_eq!(epoch.value(), self.model.generation);
        observe_state(&self.owner, id, self.reach, "starting");
        assert!(self.owner.begin_door_start(&self.primary).is_err());
        assert!(self.owner.begin_load(&self.session, id, epoch).is_err());
        let mut start = Restore {
            owner: &mut self.owner,
            session: &self.session,
            home: &self.primary,
            epoch,
            previous,
        };
        for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(4)) {
            check_wrong_confirmation(case, &mut start, &self.sibling, self.reach);
        }
        assert!(matches!(
            self.owner.confirm_door_ready(id, previous),
            Err(Error::StaleDoorEpoch { .. })
        ));
        self.model.check(&self.owner, &self.session, id, false);
        self.sibling.assert_live(&self.owner);
        let ready = self.model.generation == 1 || case.draw(gs::booleans());
        if ready {
            self.ready_generation(case, epoch, previous);
        }
        if case.draw(gs::booleans()) {
            self.crash(case, epoch, ready);
        } else {
            self.stop(epoch, ready);
        }
        epoch
    }
}

fn history(case: &hegel::TestCase, reach: &mut ReachTracker) {
    let primary = home(case.draw(gs::integers::<u8>().max_value(200)));
    let sibling_home = home(250);
    let clock = manual_clock();
    let backoff = case.draw(gs::integers::<u64>().min_value(1).max_value(10_000));
    let mut owner =
        AntigravityDoorLifecycleOwner::new(clock.clone(), Duration::from_millis(backoff));
    let sibling_epoch = owner.begin_door_start(&sibling_home).unwrap();
    owner
        .confirm_door_ready(sibling_home.profile_id, sibling_epoch)
        .unwrap();
    let sibling = Sibling {
        session: session(&sibling_home, "sibling"),
        home: sibling_home,
        epoch: sibling_epoch,
    };
    load(
        &mut owner,
        &sibling.session,
        sibling.home.profile_id,
        sibling.epoch,
    );
    let mut run = History {
        session: session(&primary, "primary"),
        owner,
        clock,
        primary,
        sibling,
        model: PinModel::default(),
        backoff,
        reach,
    };
    let mut previous = DoorEpoch::initial();
    for _ in 0..case.draw(gs::integers::<u8>().min_value(3).max_value(9)) {
        previous = run.generation(case, previous);
    }
    run.reach.mark("history");
}

#[test]
fn antigravity_door_histories_restore_only_the_pinned_profile_on_the_current_epoch() {
    let mut reach = ReachTracker::new(&[
        "history",
        "stopped",
        "starting",
        "ready",
        "unhealthy",
        "stopping",
        "moved home refused",
        "first load",
        "prompt before the load refused",
        "wrong profile load refused",
        "stale confirmation",
        "wrong mode",
        "moved home",
        "dropped home",
        "unpinned token storage",
        "redirected gemini directory",
        "load then dispatch",
        "defer",
        "load failed",
        "liveness cleared",
        "stale epoch prompt refused",
        "sibling unaffected",
        "backoff refused",
        "crash ready",
        "crash starting",
        "stop ready",
        "stop starting",
    ]);
    hegel::Hegel::new(|case| history(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(300))
        .run();
    reach.assert_all_reached();
    eprintln!("{reach:?}");
}

#[test]
fn a_handle_is_alive_only_for_its_exact_ready_epoch() {
    let clock = manual_clock();
    let mut owner = AntigravityDoorLifecycleOwner::new(clock.clone(), Duration::from_millis(5));
    let primary = home(1);
    let first = owner.begin_door_start(&primary).unwrap();
    let handle = owner.confirm_door_ready(primary.profile_id, first).unwrap();
    assert!(handle.is_alive());
    owner.on_door_crashed(primary.profile_id, first).unwrap();
    assert!(!handle.is_alive());
    clock.advance(Duration::from_millis(5)).unwrap();
    let second = owner.begin_door_start(&primary).unwrap();
    let next = owner
        .confirm_door_ready(primary.profile_id, second)
        .unwrap();
    assert!(next.is_alive());
    assert!(
        !handle.is_alive(),
        "a later epoch never revives an earlier handle"
    );
    drop(owner);
    assert!(!next.is_alive(), "dropping the owner clears liveness");
}
