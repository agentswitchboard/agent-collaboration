use super::*;
use crate::{GrokDoorLifecycleOwner, GrokLaunchEnvironment, GrokLaunchSpec};
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use std::{sync::Arc, time::Duration};
use switchboard_account_contracts::{EpochBoundAppServerLiveness, LaunchMode};
use workspace_ids::SessionRef;

#[test]
fn only_a_confirmed_generation_can_dispatch() {
    let mut reach = ReachTracker::new(&[
        "starting",
        "ready",
        "unhealthy",
        "restore",
        "failed_start",
        "stale",
    ]);
    hegel::Hegel::new(|case| {
        let clock = Arc::new(router_clock::ManualClock::new(
            chrono::DateTime::from_timestamp_millis(100).unwrap(),
        ));
        let backoff = case.draw(gs::integers::<u32>().min_value(1).max_value(100_000));
        let delay = Duration::from_millis(u64::from(backoff));
        let mut owner = GrokDoorLifecycleOwner::new(clock.clone(), delay);
        let id = AccountProfileId::new_v7(1, [case.draw(gs::integers::<u8>()); 10]);
        let home = GrokProfileHome {
            profile_id: id,
            root: PathBuf::from("/fixture"),
            read_only_skill_roots: vec![PathBuf::from("/fixture/skills")],
            socket: PathBuf::from("/fixture/leader.sock"),
        };
        let session = SessionRef {
            machine_id: String::from(id).parse().unwrap(),
            session_id: "first".parse().unwrap(),
        };
        let mut handles = Vec::new();
        let launches = case.draw(gs::integers::<u64>().min_value(3).max_value(10));
        for generation in 1..=launches {
            let mode = if generation == 1 {
                LaunchMode::Create
            } else {
                LaunchMode::RestorePinned {
                    session: session.clone(),
                }
            };
            let epoch = owner
                .prepare_session_door(&home, &session, mode.clone())
                .unwrap();
            assert_eq!(epoch.value(), generation);
            let handle = owner.liveness(id, epoch).unwrap();
            assert!(!handle.is_alive());
            assert!(owner.validate_prompt_dispatch(&session, id, epoch).is_err());
            assert!(owner.validate_warm_dispatch(&session, id).is_err());
            reach.mark("starting");
            let mut spec = GrokLaunchSpec {
                read_only_skill_roots: home.read_only_skill_roots.clone(),
                home: home.clone(),
                door_epoch: epoch,
                mode,
                arguments: vec![],
                environment: GrokLaunchEnvironment::isolated(&home).unwrap(),
                session: Some(session.clone()),
                expires_at_ms: None,
            };
            spec.read_only_skill_roots.push("/sibling/skills".into());
            assert!(matches!(
                owner.confirm_runtime(&spec),
                Err(Error::OutsideScope)
            ));
            spec.read_only_skill_roots.pop();
            if generation > 1 && case.draw(gs::booleans()) {
                owner.fail_door_start(id, epoch).unwrap();
                assert!(
                    owner
                        .confirm_door_ready(id, epoch, &session, &spec)
                        .is_err()
                );
                reach.mark("failed_start");
            } else {
                owner
                    .confirm_door_ready(id, epoch, &session, &spec)
                    .unwrap();
                assert!(handle.is_alive());
                owner.validate_prompt_dispatch(&session, id, epoch).unwrap();
                owner.validate_warm_dispatch(&session, id).unwrap();
                reach.mark("ready");
                if generation > 1 {
                    reach.mark("restore");
                }
                for previous in &handles {
                    let previous: &crate::GrokEpochLiveness = previous;
                    assert!(!previous.is_alive());
                    assert!(
                        owner
                            .on_door_crashed(id, previous.expected_epoch())
                            .is_err()
                    );
                    assert!(
                        owner
                            .validate_prompt_dispatch(&session, id, previous.expected_epoch())
                            .is_err()
                    );
                    reach.mark("stale");
                }
                owner.on_door_crashed(id, epoch).unwrap();
            }
            assert!(!handle.is_alive());
            handles.push(handle);
            assert!(
                owner
                    .prepare_session_door(
                        &home,
                        &session,
                        LaunchMode::RestorePinned {
                            session: session.clone()
                        }
                    )
                    .is_err()
            );
            reach.mark("unhealthy");
            clock.advance(delay).unwrap();
        }
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    reach.assert_all_reached();
}
