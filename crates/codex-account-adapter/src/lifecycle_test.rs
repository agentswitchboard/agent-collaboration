use super::*;
use crate::{build_launch_spec, socket_path_for};
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use router_clock::ManualClock;
use std::path::Path;
use switchboard_account_contracts::HarnessAuthMethod;

fn managed_home(root: &str, id: AccountProfileId) -> ProfileHomeSpec {
    let root = Path::new(root);
    ProfileHomeSpec {
        profile_id: id,
        auth_method: HarnessAuthMethod::OAuth,
        root_dir: root.join("harness-profiles").join(String::from(id)),
        socket_path: socket_path_for(root, id).unwrap(),
    }
}

// The model counts launches independently of the reducer. A pin is usable
// only in the generation where attach or a valid restore last succeeded.
#[derive(Default)]
struct PinModel {
    generation: u64,
    pinned_generation: Option<u64>,
    handles: Vec<CodexEpochLivenessHandle>,
}

impl PinModel {
    fn check(
        &self,
        owner: &AppServerLifecycleOwner,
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

/// A launch made for anything but this door's own folder never opens it, whatever a caller
/// mixed up.
fn check_wrong_launch(
    case: &hegel::TestCase,
    owner: &mut AppServerLifecycleOwner,
    home: &ProfileHomeSpec,
    epoch: DoorEpoch,
    reach: &mut ReachTracker,
) {
    let mut candidate = home.clone();
    let mut mode = LaunchMode::Create;
    let sibling = AccountProfileId::new_v7(2, [7; 10]);
    let fault = case.draw(gs::integers::<u8>().max_value(5));
    let label = match fault {
        0 => {
            candidate.profile_id = sibling;
            candidate.root_dir = "default".into();
            "unmanaged sibling"
        }
        1 => {
            candidate = managed_home("state", sibling);
            candidate.socket_path = home.socket_path.clone();
            "managed sibling"
        }
        2 => {
            candidate = managed_home("foreign", home.profile_id);
            "foreign root"
        }
        3 => {
            mode = LaunchMode::RestorePinned {
                session: SessionRef {
                    machine_id: String::from(sibling).parse().unwrap(),
                    session_id: "other".parse().unwrap(),
                },
            };
            "wrong mode"
        }
        4 => {
            candidate.socket_path = managed_home("state", sibling).socket_path;
            "wrong socket"
        }
        _ => "wrong environment",
    };
    let remote = case.draw(gs::booleans());
    let mut launch = build_launch_spec(Path::new("codex"), &candidate, epoch, mode, remote);
    if fault == 5 {
        launch.environment.clear();
    }
    let result = owner.confirm_startup(home.profile_id, &launch);
    assert!(
        matches!(result, Err(Error::InvalidProfileDirectory { .. })),
        "{label}"
    );
    assert_eq!(
        owner.door_state(home.profile_id),
        Some(RuntimeState::Starting { epoch }),
        "{label}"
    );
    reach.mark(label);
}

fn history(case: &hegel::TestCase, reach: &mut ReachTracker) {
    let id = AccountProfileId::new_v7(1, [case.draw(gs::integers::<u8>()); 10]);
    let home = managed_home("state", id);
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
    let backoff = case.draw(gs::integers::<u64>().min_value(1).max_value(10_000));
    let mut owner = AppServerLifecycleOwner::new(clock.clone(), Duration::from_millis(backoff));
    let session = SessionRef {
        machine_id: String::from(id).parse().unwrap(),
        session_id: "model".parse().unwrap(),
    };
    let mut model = PinModel::default();
    let mut previous = DoorEpoch::initial();
    let rounds = case.draw(gs::integers::<u8>().min_value(3).max_value(9));
    for _ in 0..rounds {
        if model.generation > 0 {
            let mut changed = home.clone();
            let change = match case.draw(gs::integers::<u8>().max_value(2)) {
                0 => {
                    changed.auth_method = HarnessAuthMethod::ApiKey;
                    "changed method"
                }
                1 => {
                    changed.root_dir = "elsewhere".into();
                    "changed directory"
                }
                _ => {
                    changed.socket_path = "elsewhere.sock".into();
                    "changed socket"
                }
            };
            assert!(matches!(
                owner.start_door(&changed),
                Err(Error::InvalidProfileDirectory { .. })
            ));
            reach.mark(change);
        }
        let epoch = owner.start_door(&home).unwrap();
        model.generation += 1;
        assert_eq!(epoch.value(), model.generation);
        assert!(owner.start_door(&home).is_err());
        assert!(owner.begin_load(&session, id, epoch).is_err());
        let launch_on = |epoch, remote| {
            let codex = Path::new("codex");
            build_launch_spec(codex, &home, epoch, LaunchMode::Create, remote)
        };
        assert!(matches!(
            owner.confirm_startup(id, &launch_on(previous, false)),
            Err(Error::StaleDoorEpoch { .. })
        ));
        for _ in 0..case.draw(gs::integers::<u8>().max_value(3)) {
            check_wrong_launch(case, &mut owner, &home, epoch, reach);
        }
        model.check(&owner, &session, id, false);
        reach.mark("start");
        let ready = model.generation == 1 || case.draw(gs::booleans());
        if ready {
            let remote = case.draw(gs::booleans());
            let handle = owner
                .confirm_startup(id, &launch_on(epoch, remote))
                .unwrap();
            reach.mark(if remote {
                "remote launch"
            } else {
                "local launch"
            });
            assert_eq!(handle.expected_epoch(), epoch);
            model.handles.push(handle);
            assert!(
                owner
                    .confirm_startup(id, &launch_on(epoch, remote))
                    .is_err()
            );
            assert!(owner.on_door_crashed(id, previous).is_err());
            assert!(owner.stop_door(id, previous).is_err());
            model.check(&owner, &session, id, true);
            reach.mark("ready");
            let first = model.pinned_generation.is_none();
            assert!(owner.validate_prompt_dispatch(&session, id, epoch).is_err());
            if !first {
                reach.mark("fenced");
            }
            let sibling = AccountProfileId::new_v7(3, [8; 10]);
            assert!(owner.begin_load(&session, sibling, epoch).is_err());
            assert!(owner.begin_load(&session, id, previous).is_err());
            match case.draw(gs::integers::<u8>().max_value(3)) {
                0 => {
                    model.check(&owner, &session, id, true);
                    reach.mark("defer");
                }
                1 => {
                    owner.begin_load(&session, id, epoch).unwrap();
                    assert!(owner.begin_load(&session, id, epoch).is_err());
                    assert_eq!(owner.active_sessions(), std::slice::from_ref(&session));
                    owner.fail_load(&session, id, epoch).unwrap();
                    assert!(owner.confirm_load(&session, id, epoch).is_err());
                    assert!(owner.active_sessions().is_empty());
                    model.check(&owner, &session, id, true);
                    reach.mark("failed load");
                }
                ends => {
                    owner.begin_load(&session, id, epoch).unwrap();
                    assert!(owner.validate_prompt_dispatch(&session, id, epoch).is_err());
                    owner.confirm_load(&session, id, epoch).unwrap();
                    assert!(owner.begin_load(&session, id, epoch).is_err());
                    model.pinned_generation = Some(model.generation);
                    model.check(&owner, &session, id, true);
                    reach.mark(if first { "first load" } else { "loaded again" });
                    if ends == 3 {
                        owner.close_session(&session);
                        model.pinned_generation = None;
                        model.check(&owner, &session, id, true);
                        reach.mark("closed");
                    }
                }
            }
        }
        if case.draw(gs::booleans()) {
            owner.on_door_crashed(id, epoch).unwrap();
            model.check(&owner, &session, id, false);
            reach.mark(if ready {
                "crash ready"
            } else {
                "crash starting"
            });
            clock.advance(Duration::from_millis(backoff - 1)).unwrap();
            assert!(owner.start_door(&home).is_err());
            reach.mark("early restart");
            clock
                .advance(Duration::from_millis(
                    case.draw(gs::integers::<u64>().min_value(1).max_value(100)),
                ))
                .unwrap();
        } else {
            owner.stop_door(id, epoch).unwrap();
            model.check(&owner, &session, id, false);
            assert!(owner.stop_door(id, epoch).is_err());
            reach.mark(if ready { "stop ready" } else { "stop starting" });
        }
        previous = epoch;
    }
    reach.mark("history");
}

#[test]
fn lifecycle_histories_open_only_the_own_folder_and_load_on_the_current_generation() {
    let mut reach = ReachTracker::new(&[
        "history",
        "start",
        "changed method",
        "changed directory",
        "changed socket",
        "ready",
        "first load",
        "fenced",
        "unmanaged sibling",
        "managed sibling",
        "foreign root",
        "wrong socket",
        "wrong mode",
        "wrong environment",
        "remote launch",
        "local launch",
        "loaded again",
        "failed load",
        "closed",
        "defer",
        "early restart",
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
fn only_successful_device_completion_clears_signed_out_state() {
    use crate::wire::{JsonRpcFrame, decode_json_rpc_response};
    let id = AccountProfileId::new_v7(1, [2; 10]);
    let mut owner = AppServerLifecycleOwner::new(
        Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap())),
        Duration::from_secs(1),
    );
    owner
        .apply_notification(
            id,
            CodexWireNotification::Account(AccountUpdateSignal::SignedOut),
            1,
        )
        .unwrap();
    for success in [false, true] {
        let message = serde_json::json!({"method":"account/login/completed","params":{"loginId":"fixture","success":success}});
        let JsonRpcFrame::Notification(event) =
            decode_json_rpc_response(&serde_json::to_vec(&message).unwrap()).unwrap()
        else {
            panic!("expected completion")
        };
        assert!(matches!(event, CodexWireNotification::LoginCompleted(_)));
        assert!(owner.apply_notification(id, event, 2).unwrap().is_empty());
        assert_eq!(owner.is_signed_out(id), !success);
    }
}
