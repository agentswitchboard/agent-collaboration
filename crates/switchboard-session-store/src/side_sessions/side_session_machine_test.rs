use super::*;
use LeaseLifetime::{Disposed, Followed, Keeping, Kept, Unfollowed};
use SideLifecycleEvent::{
    BeginKeep, DisposeRequested, ExpireDue, FollowEnded, FollowStarted, KeepPromoted, KeepRejected,
    ParentArchived, RestartAnchored,
};
use SideLifecycleRefusal as Refusal;
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use state_machine_core::check_state_machine_transitions;

fn request() -> RequestId {
    "019f0000-0000-7000-8000-000000000022".parse().unwrap()
}
fn events(now_ms: i64, ttl_ms: i64) -> Vec<SideLifecycleEvent> {
    vec![
        FollowStarted { now_ms },
        FollowEnded { now_ms, ttl_ms },
        RestartAnchored { now_ms, ttl_ms },
        ExpireDue { now_ms },
        ParentArchived,
        BeginKeep {
            request_id: request(),
            now_ms,
        },
        KeepPromoted,
        KeepRejected {
            followed: true,
            now_ms,
            ttl_ms,
        },
        KeepRejected {
            followed: false,
            now_ms,
            ttl_ms,
        },
        DisposeRequested,
    ]
}

#[test]
fn declared_transitions_cover_every_state_and_event() {
    let states = [
        Followed,
        Unfollowed {
            since_ms: 0,
            expires_ms: 10,
        },
        Keeping(request()),
        Kept,
        Disposed,
    ];
    check_state_machine_transitions::<SideSessionMachine>(states.into_iter().flat_map(|s| {
        events(9, 10)
            .into_iter()
            .chain(events(10, 10))
            .map(move |e| (s.clone(), e))
    }))
    .unwrap();
}

#[test]
fn generated_leases_preserve_pending_promotions_and_terminal_outcomes() {
    let mut reach = ReachTracker::new(&[
        "followed",
        "unfollowed",
        "keeping",
        "kept",
        "disposed",
        "keepInProgress",
        "alreadyDisposed",
        "refuseKept",
        "immuneExpiry",
        "immuneArchive",
    ]);
    hegel::Hegel::new(|case| {
        let now_ms = case.draw(gs::integers::<i64>().min_value(0).max_value(1_000_000));
        let ttl_ms = case.draw(gs::integers::<i64>().min_value(1).max_value(600_000));
        let expires_ms = now_ms + ttl_ms;
        let start = case.draw(gs::sampled_from(vec![
            RestartAnchored { now_ms, ttl_ms },
            FollowEnded { now_ms, ttl_ms },
        ]));
        let mut state = Followed;
        reach.mark("followed");
        let mut step = |event, expected: LeaseLifetime| {
            let (next, effects) = SideSessionMachine::transition(&state, event).unwrap();
            assert_eq!(next, expected);
            assert_eq!(effects.is_empty(), next == state);
            state = next;
        };
        step(
            start,
            Unfollowed {
                since_ms: now_ms,
                expires_ms,
            },
        );
        reach.mark("unfollowed");
        step(
            ExpireDue {
                now_ms: expires_ms - 1,
            },
            Unfollowed {
                since_ms: now_ms,
                expires_ms,
            },
        );
        let begin = |now_ms| BeginKeep {
            request_id: request(),
            now_ms,
        };
        let refuse = |state: &LeaseLifetime, event, reason| {
            assert_eq!(
                SideSessionMachine::transition(state, event),
                Err(TransitionError::Domain(reason))
            );
        };
        let expired = Unfollowed {
            since_ms: now_ms,
            expires_ms,
        };
        refuse(&expired, begin(expires_ms), Refusal::AlreadyDisposed);
        refuse(
            &expired,
            FollowStarted { now_ms: expires_ms },
            Refusal::AlreadyDisposed,
        );
        reach.mark("alreadyDisposed");
        step(
            FollowStarted {
                now_ms: expires_ms - 1,
            },
            Followed,
        );
        step(begin(expires_ms), Keeping(request()));
        reach.mark("keeping");
        step(ExpireDue { now_ms: expires_ms }, Keeping(request()));
        reach.mark("immuneExpiry");
        step(ParentArchived, Keeping(request()));
        reach.mark("immuneArchive");
        refuse(&state, DisposeRequested, Refusal::KeepInProgress);
        reach.mark("keepInProgress");
        let promoted = case.draw(gs::booleans());
        let terminal = if promoted {
            let (next, _) = SideSessionMachine::transition(&state, KeepPromoted).unwrap();
            assert_eq!(next, Kept);
            reach.mark("kept");
            next
        } else {
            let followed = case.draw(gs::booleans());
            let (active, _) = SideSessionMachine::transition(
                &state,
                KeepRejected {
                    followed,
                    now_ms,
                    ttl_ms,
                },
            )
            .unwrap();
            assert_eq!(active, if followed { Followed } else { expired });
            let event = if followed {
                ParentArchived
            } else {
                ExpireDue { now_ms: expires_ms }
            };
            let (next, _) = SideSessionMachine::transition(&active, event).unwrap();
            assert_eq!(next, Disposed);
            reach.mark("disposed");
            next
        };
        for event in events(now_ms, ttl_ms) {
            if promoted {
                refuse(&terminal, event, Refusal::Kept);
                reach.mark("refuseKept");
            } else {
                refuse(&terminal, event, Refusal::AlreadyDisposed);
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(150))
    .run();
    reach.assert_all_reached();
}
