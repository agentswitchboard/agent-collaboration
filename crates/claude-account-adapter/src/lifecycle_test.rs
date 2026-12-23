use super::*;
use crate::{ClaudeCredentialSource, launch_spec::build_launch_spec, test_fixtures::manual_clock};
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use std::path::PathBuf;

fn home(seed: u8) -> ClaudeProfileHome {
    let profile_id = AccountProfileId::new_v7(1, [seed; 10]);
    let config_dir = PathBuf::from("/state/accounts/claude")
        .join(String::from(profile_id))
        .join("config");
    ClaudeProfileHome {
        profile_id,
        skill_roots: vec![config_dir.join("skills"), config_dir.join("plugins")],
        config_dir,
    }
}

fn session(home: &ClaudeProfileHome, name: &str) -> SessionRef {
    SessionRef {
        machine_id: String::from(home.profile_id).parse().unwrap(),
        session_id: name.parse().unwrap(),
    }
}

fn build(home: &ClaudeProfileHome, epoch: DoorEpoch, mode: LaunchMode) -> ClaudeLaunchSpec {
    build_launch_spec(
        home,
        epoch,
        mode,
        ClaudeCredentialSource::PersonalLogin,
        Vec::new(),
    )
    .unwrap()
}

/// An independent model: a pin is usable only in the generation where attach or
/// a valid restore last succeeded, and only while that generation is ready.
#[derive(Default)]
struct PinModel {
    generation: u64,
    pinned_generation: Option<u64>,
    handles: Vec<ClaudeEpochLivenessHandle>,
}

impl PinModel {
    fn check(
        &self,
        owner: &ClaudeDoorLifecycleOwner,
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
    home: ClaudeProfileHome,
    session: SessionRef,
    epoch: DoorEpoch,
}

impl Sibling {
    fn assert_live(&self, owner: &ClaudeDoorLifecycleOwner) {
        owner
            .validate_prompt_dispatch(&self.session, self.home.profile_id, self.epoch)
            .unwrap();
    }
}

fn observe_state(owner: &ClaudeDoorLifecycleOwner, id: AccountProfileId, reach: &mut ReachTracker) {
    reach.mark(match owner.door_state(id).unwrap() {
        RuntimeState::Stopped { .. } => "stopped",
        RuntimeState::Starting { .. } => "starting",
        RuntimeState::Ready { .. } => "ready",
        RuntimeState::Unhealthy { .. } => "unhealthy",
        RuntimeState::Stopping { .. } => "stopping",
    });
}

struct Restore<'a> {
    owner: &'a mut ClaudeDoorLifecycleOwner,
    session: &'a SessionRef,
    home: &'a ClaudeProfileHome,
    epoch: DoorEpoch,
    previous: DoorEpoch,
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
    let fault = case.draw(gs::integers::<u8>().max_value(5));
    let (label, launch) = match fault {
        0 => ("sibling home", build(&sibling.home, r.epoch, mode)),
        1 => ("stale builder", build(r.home, r.previous, mode)),
        2 => ("wrong mode", build(r.home, r.epoch, LaunchMode::Create)),
        3 => {
            let mut spec = build(r.home, r.epoch, mode);
            spec.config_dir = sibling.home.config_dir.clone();
            ("moved directory", spec)
        }
        4 => {
            let mut spec = build(r.home, r.epoch, mode);
            spec.env_overrides
                .retain(|(name, _)| name != "CLAUDE_CONFIG_DIR");
            ("dropped directory", spec)
        }
        _ => {
            let mut spec = build(r.home, r.epoch, mode);
            spec.strip_env_vars
                .retain(|name| *name != "ANTHROPIC_BASE_URL");
            ("unstripped proxy", spec)
        }
    };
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

fn history(case: &hegel::TestCase, reach: &mut ReachTracker) {
    let primary = home(case.draw(gs::integers::<u8>().max_value(200)));
    let sibling_home = home(250);
    let id = primary.profile_id;
    let clock = manual_clock();
    let backoff = case.draw(gs::integers::<u64>().min_value(1).max_value(10_000));
    let mut owner = ClaudeDoorLifecycleOwner::new(clock.clone(), Duration::from_millis(backoff));
    let sibling_session = session(&sibling_home, "sibling");
    let sibling_epoch = owner
        .prepare_session_door(&sibling_home, &sibling_session, &LaunchMode::Create)
        .unwrap();
    owner
        .confirm_door_ready(
            &sibling_session,
            &build(&sibling_home, sibling_epoch, LaunchMode::Create),
        )
        .unwrap();
    let sibling = Sibling {
        session: sibling_session,
        home: sibling_home,
        epoch: sibling_epoch,
    };
    let session = session(&primary, "primary");
    let mut model = PinModel::default();
    let mut previous = DoorEpoch::initial();
    for _ in 0..case.draw(gs::integers::<u8>().min_value(3).max_value(9)) {
        if model.generation > 0 {
            let mut moved = primary.clone();
            moved.config_dir = sibling.home.config_dir.clone();
            assert!(matches!(
                owner.start_door(&moved),
                Err(Error::InvalidProfileDirectory { .. })
            ));
            reach.mark("moved home refused");
        }
        let epoch = owner.start_door(&primary).unwrap();
        model.generation += 1;
        assert_eq!(epoch.value(), model.generation);
        observe_state(&owner, id, reach);
        assert!(owner.start_door(&primary).is_err());
        assert!(
            owner
                .attach_pinned_session(session.clone(), id, epoch)
                .is_err()
        );
        assert!(matches!(
            owner.mark_ready(id, previous),
            Err(Error::StaleDoorEpoch { .. })
        ));
        model.check(&owner, &session, id, false);
        sibling.assert_live(&owner);
        let ready = model.generation == 1 || case.draw(gs::booleans());
        if ready {
            let handle = owner.mark_ready(id, epoch).unwrap();
            assert_eq!(handle.expected_epoch(), epoch);
            model.handles.push(handle);
            observe_state(&owner, id, reach);
            assert!(owner.on_door_crashed(id, previous).is_err());
            model.check(&owner, &session, id, true);
            if model.pinned_generation.is_none() {
                owner
                    .attach_pinned_session(session.clone(), id, epoch)
                    .unwrap();
                model.pinned_generation = Some(model.generation);
                model.check(&owner, &session, id, true);
                reach.mark("attach");
            } else {
                assert!(owner.validate_prompt_dispatch(&session, id, epoch).is_err());
                reach.mark("pre-restore prompt refused");
                let mut restore = Restore {
                    owner: &mut owner,
                    session: &session,
                    home: &primary,
                    epoch,
                    previous,
                };
                check_wrong_profile(&mut restore, &sibling, reach);
                for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(4)) {
                    check_wrong_builder(case, &mut restore, &sibling, reach);
                }
                if case.draw(gs::booleans()) {
                    let spec = owner
                        .restore_pinned_session(&session, id, epoch, |mode| {
                            Ok(build(&primary, epoch, mode))
                        })
                        .unwrap();
                    assert_eq!(
                        spec.mode,
                        LaunchMode::RestorePinned {
                            session: session.clone()
                        }
                    );
                    assert_eq!(
                        (spec.config_dir.clone(), spec.epoch),
                        (primary.config_dir.clone(), epoch)
                    );
                    model.pinned_generation = Some(model.generation);
                    model.check(&owner, &session, id, true);
                    owner.validate_prompt_dispatch(&session, id, epoch).unwrap();
                    reach.mark("restore then dispatch");
                } else {
                    model.check(&owner, &session, id, true);
                    reach.mark("defer");
                }
            }
        }
        if case.draw(gs::booleans()) {
            let was_live = ready && model.pinned_generation == Some(model.generation);
            owner.on_door_crashed(id, epoch).unwrap();
            observe_state(&owner, id, reach);
            model.check(&owner, &session, id, false);
            if let Some(handle) = model.handles.last().filter(|_| ready) {
                assert!(!handle.is_alive());
                reach.mark("liveness cleared");
            }
            if was_live {
                assert!(owner.validate_prompt_dispatch(&session, id, epoch).is_err());
                reach.mark("stale epoch prompt refused");
            }
            sibling.assert_live(&owner);
            reach.mark("sibling unaffected");
            reach.mark(if ready {
                "crash ready"
            } else {
                "crash starting"
            });
            clock.advance(Duration::from_millis(backoff - 1)).unwrap();
            assert!(owner.start_door(&primary).is_err());
            reach.mark("backoff refused");
            clock
                .advance(Duration::from_millis(
                    case.draw(gs::integers::<u64>().min_value(1).max_value(100)),
                ))
                .unwrap();
        } else {
            owner.begin_stop(id, epoch).unwrap();
            observe_state(&owner, id, reach);
            model.check(&owner, &session, id, false);
            assert!(owner.validate_prompt_dispatch(&session, id, epoch).is_err());
            owner.finish_stop(id, epoch).unwrap();
            observe_state(&owner, id, reach);
            assert!(owner.stop_door(id, epoch).is_err());
            sibling.assert_live(&owner);
            reach.mark(if ready { "stop ready" } else { "stop starting" });
        }
        previous = epoch;
    }
    reach.mark("history");
}

#[test]
fn claude_door_histories_restore_only_the_pinned_profile_on_the_current_epoch() {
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
        "moved directory",
        "dropped directory",
        "unstripped proxy",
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
