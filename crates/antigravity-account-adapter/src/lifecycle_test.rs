use super::*;
use crate::{
    AntigravityCredentialSource, launch_spec::build_launch_spec, test_fixtures::manual_clock,
};
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use std::path::{Path, PathBuf};

fn home(seed: u8) -> AntigravityProfileHome {
    let profile_id = AccountProfileId::new_v7(1, [seed; 10]);
    let home = PathBuf::from("/state/accounts/antigravity")
        .join(String::from(profile_id))
        .join("home");
    let app_data_dir = home.join(".gemini/antigravity-cli");
    AntigravityProfileHome {
        profile_id,
        skill_roots: vec![app_data_dir.join("skills"), app_data_dir.join("plugins")],
        gemini_dir: home.join(".gemini"),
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
    build_launch_spec(
        home,
        Path::new("/host/.gemini"),
        "../state/data".to_owned(),
        epoch,
        mode,
        AntigravityCredentialSource::PersonalOAuthLogin,
        Vec::new(),
    )
    .unwrap()
}

/// An independent model: a pin is usable only in the generation where attach or a valid
/// restore last succeeded, and only while that generation is ready.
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

fn faulty_spec(
    fault: u8,
    r: &Restore<'_>,
    sibling: &Sibling,
    mode: LaunchMode,
) -> (&'static str, AntigravityLaunchSpec) {
    match fault {
        0 => ("sibling home", build(&sibling.home, r.epoch, mode)),
        1 => ("stale builder", build(r.home, r.previous, mode)),
        2 => ("wrong mode", build(r.home, r.epoch, LaunchMode::Create)),
        3 => {
            let mut spec = build(r.home, r.epoch, mode);
            spec.profile_home = sibling.home.home.clone();
            ("moved home", spec)
        }
        4 => {
            let mut spec = build(r.home, r.epoch, mode);
            spec.env_overrides.retain(|(name, _)| name != "HOME");
            ("dropped home", spec)
        }
        5 => {
            let mut spec = build(r.home, r.epoch, mode);
            spec.env_overrides
                .retain(|(name, _)| name != "AGY_CLI_FORCE_FILE_TOKEN_STORAGE");
            ("unpinned token storage", spec)
        }
        _ => {
            let mut spec = build(r.home, r.epoch, mode);
            spec.strip_env_vars.retain(|name| *name != "GEMINI_API_KEY");
            ("unstripped api key", spec)
        }
    }
}

fn check_wrong_builder(
    case: &hegel::TestCase,
    r: &mut Restore<'_>,
    sibling: &Sibling,
    reach: &mut ReachTracker,
) {
    let session = r.session.clone();
    let mode = LaunchMode::RestorePinned {
        session: session.clone(),
    };
    let fault = case.draw(gs::integers::<u8>().max_value(6));
    let (label, launch) = faulty_spec(fault, r, sibling, mode);
    let id = r.home.profile_id;
    let result = r
        .owner
        .restore_pinned_session(&session, id, r.epoch, |_| Ok(launch));
    assert!(
        matches!(result, Err(Error::PinnedSessionFenced { .. })),
        "{label}"
    );
    assert!(
        r.owner
            .validate_prompt_dispatch(&session, id, r.epoch)
            .is_err()
    );
    reach.mark(label);
}

fn check_wrong_profile(r: &mut Restore<'_>, sibling: &Sibling, reach: &mut ReachTracker) {
    let wrong = sibling.home.profile_id;
    let mode = LaunchMode::RestorePinned {
        session: r.session.clone(),
    };
    let restore = r
        .owner
        .restore_pinned_session(r.session, wrong, sibling.epoch, |mode| {
            Ok(build(&sibling.home, sibling.epoch, mode))
        });
    assert!(
        matches!(restore, Err(Error::PinnedProfileMismatch { pinned, requested, .. })
        if pinned == r.home.profile_id && requested == wrong)
    );
    let bind = r
        .owner
        .prepare_session_door(&sibling.home, r.session, &mode);
    assert!(matches!(bind, Err(Error::PinnedProfileMismatch { .. })));
    assert!(
        r.owner
            .validate_prompt_dispatch(r.session, wrong, sibling.epoch)
            .is_err()
    );
    sibling.assert_live(r.owner);
    reach.mark("wrong profile restore refused");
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
            self.owner
                .attach_pinned_session(self.session.clone(), id, epoch)
                .unwrap();
            self.model.pinned_generation = Some(self.model.generation);
            self.model.check(&self.owner, &self.session, id, true);
            self.reach.mark("attach");
            return;
        }
        assert!(
            self.owner
                .validate_prompt_dispatch(&self.session, id, epoch)
                .is_err()
        );
        self.reach.mark("pre-restore prompt refused");
        let mut restore = Restore {
            owner: &mut self.owner,
            session: &self.session,
            home: &self.primary,
            epoch,
            previous,
        };
        check_wrong_profile(&mut restore, &self.sibling, self.reach);
        for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(4)) {
            check_wrong_builder(case, &mut restore, &self.sibling, self.reach);
        }
        if case.draw(gs::booleans()) {
            let primary = self.primary.clone();
            let spec = self
                .owner
                .restore_pinned_session(&self.session, id, epoch, |mode| {
                    Ok(build(&primary, epoch, mode))
                })
                .unwrap();
            assert_eq!(
                spec.mode,
                LaunchMode::RestorePinned {
                    session: self.session.clone()
                }
            );
            assert_eq!(
                (spec.profile_home.clone(), spec.epoch),
                (self.primary.home.clone(), epoch)
            );
            self.model.pinned_generation = Some(self.model.generation);
            self.model.check(&self.owner, &self.session, id, true);
            self.owner
                .validate_prompt_dispatch(&self.session, id, epoch)
                .unwrap();
            self.reach.mark("restore then dispatch");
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
        assert!(
            self.owner
                .attach_pinned_session(self.session.clone(), id, epoch)
                .is_err()
        );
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
    owner
        .attach_pinned_session(
            sibling.session.clone(),
            sibling.home.profile_id,
            sibling.epoch,
        )
        .unwrap();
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
        "attach",
        "pre-restore prompt refused",
        "wrong profile restore refused",
        "sibling home",
        "stale builder",
        "wrong mode",
        "moved home",
        "dropped home",
        "unpinned token storage",
        "unstripped api key",
        "restore then dispatch",
        "defer",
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
