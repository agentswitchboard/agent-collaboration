#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use crate::exhaustion_episodes::ExhaustionEpisodeTracker;
use reach_test_support::ReachTracker;
use std::{
    collections::BTreeSet,
    task::{Context, Poll, Waker},
};
use switchboard_account_contracts::{AccountHarnessKind, AccountRouterHookEventId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Exhaust,
    Fail,
    Partial,
    Cancel,
    Recover,
}
use Action::{Cancel, Exhaust, Fail, Partial, Recover};

struct Routes {
    action: Mutex<Action>,
    events: Mutex<Vec<Event>>,
    receipts: Mutex<BTreeSet<(crate::ExhaustionNoticeId, String)>>,
}
impl Routes {
    fn accept(&self, name: &str, notice: &RenderedExhaustionNotice) {
        assert!(
            self.receipts
                .lock()
                .unwrap()
                .insert((notice.id, name.into())),
            "duplicate delivery to {name}"
        );
    }
}
impl ExhaustionRoutes for Routes {
    async fn parent_of(&self, delegate: &SessionRef) -> Result<DelegateParent, Error> {
        if *self.action.lock().unwrap() == Fail {
            return Err(Error::Unavailable);
        }
        let mut parent = delegate.clone();
        let name = match delegate.session_id.as_str() {
            "human" => return Ok(DelegateParent::Human),
            "remote" => {
                parent.machine_id = machine(2);
                "remote-parent"
            }
            "offline" => "offline-parent",
            _ => "local-parent",
        };
        parent.session_id = name.parse().unwrap();
        Ok(DelegateParent::Session(parent))
    }
    async fn local(&self, parent: &SessionRef, notice: &RenderedExhaustionNotice) -> LocalDelivery {
        assert_eq!(parent.machine_id, machine(1));
        if parent.session_id.as_str() == "offline-parent" {
            return LocalDelivery::NotHere;
        }
        if parent.session_id.as_str() != "local-parent" {
            self.accept(&format!("agent-{}", parent.session_id.as_str()), notice);
            return LocalDelivery::Delivered;
        }
        self.accept("local", notice);
        LocalDelivery::Delivered
    }
    async fn remote(
        &self,
        sender: &SessionRef,
        parent: &SessionRef,
        notice: &RenderedExhaustionNotice,
    ) -> Result<(), Error> {
        if parent.machine_id == machine(1) {
            assert_eq!(sender.session_id.as_str(), "offline");
            self.accept("fallback", notice);
            return Ok(());
        }
        assert_eq!(parent.machine_id, machine(2));
        let action = *self.action.lock().unwrap();
        match action {
            Partial => return Err(Error::Unavailable),
            Cancel => std::future::pending::<()>().await,
            Exhaust | Fail | Recover => {}
        }
        self.accept("remote", notice);
        Ok(())
    }
    fn human(&self, delegate: &SessionRef, notice: &RenderedExhaustionNotice) {
        assert_eq!(delegate.session_id.as_str(), "human");
        self.accept("human", notice);
    }
    fn observe(&self, event: &Event) {
        self.events.lock().unwrap().push(event.clone());
    }
}
fn machine(key: u8) -> MachineId {
    String::from(ExhaustionEpisodeId::new_v7(1, [key; 10]))
        .parse()
        .unwrap()
}
const LABELS: &[&str] = &[
    "Opening",
    "RetryOpening",
    "Exhausted",
    "recover exhausted",
    "recover retry",
    "partial skip",
    "fallback",
    "remote",
    "human skip",
    "cancel",
    "failed",
    "stable retry",
];

fn history(actions: &[Action], reach: &mut ReachTracker) {
    let scope = ExhaustionScope {
        machine_id: machine(1),
        harness: AccountHarnessKind::Codex,
        owner_person_id: machine(3).as_str().parse().unwrap(),
    };
    let delegates = ["human", "child", "sibling", "offline", "remote"].map(|name| SessionRef {
        machine_id: machine(1),
        session_id: name.parse().unwrap(),
    });
    let routes = Routes {
        action: Mutex::new(Exhaust),
        events: Mutex::default(),
        receipts: Mutex::default(),
    };
    let dispatch = ExhaustionDispatch::new(machine(1), routes);
    let tracker = ExhaustionEpisodeTracker::default();
    let mut episode = None;
    let mut complete = false;
    let mut partial = false;
    for (step, &action) in actions.iter().enumerate() {
        *dispatch.routes.action.lock().unwrap() = action;
        let now = i64::try_from(step + 1).unwrap();
        let id = ExhaustionEpisodeId::new_v7(now.unsigned_abs(), [9; 10]);
        let event_id = AccountRouterHookEventId::new_v7(now.unsigned_abs(), [5; 10]);
        let call = tracker.dispatch(&scope, &dispatch, |current| {
            if action == Recover {
                return Ok(current.map(|episode_id| Event::PoolRecovered {
                    event_id,
                    episode_id,
                    scope: scope.clone(),
                    healthy_count: 1,
                    observed_at_ms: now,
                }));
            }
            Ok(current.is_none().then(|| Event::AllAccountsExhausted {
                event_id,
                episode_id: id,
                scope: scope.clone(),
                per_profile_breakdowns: vec![],
                load_snapshot: vec![],
                earliest_reset_at_ms: None,
                time_until_earliest_reset_ms: None,
                affected_sessions: delegates.to_vec(),
                observed_at_ms: now,
            }))
        });
        // Only the simulated remote write can suspend. Dropping it cancels this opening.
        let result = {
            let mut call = std::pin::pin!(call);
            let result = call.as_mut().poll(&mut Context::from_waker(Waker::noop()));
            if result.is_pending() {
                let nested =
                    tracker.dispatch(&scope, &dispatch, |_| panic!("opening was re-entered"));
                assert!(matches!(
                    std::pin::pin!(nested)
                        .as_mut()
                        .poll(&mut Context::from_waker(Waker::noop())),
                    Poll::Ready(Ok(()))
                ));
            }
            result
        };
        let events = std::mem::take(&mut *dispatch.routes.events.lock().unwrap());
        if action == Recover {
            assert!(matches!(result, Poll::Ready(Ok(()))));
            if let Some((expected, _)) = episode.take() {
                assert!(
                    matches!(events.as_slice(),[Event::PoolRecovered{episode_id,..}] if *episode_id==expected)
                );
                assert!(dispatch.deliveries.lock().unwrap().is_empty());
                reach.mark(if complete {
                    "recover exhausted"
                } else {
                    "recover retry"
                });
            } else {
                assert!(events.is_empty())
            }
            complete = false;
            partial = false;
            continue;
        }
        if complete {
            assert!(events.is_empty());
            assert!(matches!(result, Poll::Ready(Ok(()))));
            continue;
        }
        let retry = episode.is_some();
        let (expected, opened) = *episode.get_or_insert((id, now));
        assert!(
            matches!(events.as_slice(),[Event::AllAccountsExhausted{episode_id,observed_at_ms,..}] if *episode_id==expected && *observed_at_ms==opened)
        );
        reach.mark(if retry { "stable retry" } else { "Opening" });
        match action {
            Exhaust => {
                assert!(matches!(result, Poll::Ready(Ok(()))));
                complete = true;
                reach.mark("Exhausted");
            }
            Cancel => {
                assert!(result.is_pending());
                reach.mark("cancel");
            }
            Fail | Partial => {
                assert!(matches!(result, Poll::Ready(Err(Error::Unavailable))));
                if action == Fail {
                    reach.mark("failed")
                }
            }
            Recover => panic!("recovery must not enter the opening path"),
        }
        if !complete {
            reach.mark("RetryOpening")
        }
        let receipts = dispatch.routes.receipts.lock().unwrap();
        for name in ["human", "child", "sibling", "offline", "remote"] {
            assert!(receipts.contains(&(
                crate::ExhaustionNoticeId::Pool(expected),
                format!("agent-{name}")
            )));
        }
        if action != Fail {
            for name in ["human", "local", "fallback"] {
                assert!(
                    receipts.contains(&(crate::ExhaustionNoticeId::Pool(expected), name.into()))
                );
            }
            reach.mark("fallback");
            if partial {
                reach.mark("partial skip");
                reach.mark("human skip");
            }
            partial = !complete;
        }
        assert_eq!(
            receipts.contains(&(crate::ExhaustionNoticeId::Pool(expected), "remote".into())),
            complete
        );
        if complete {
            reach.mark("remote")
        }
        assert_eq!(
            dispatch.deliveries.lock().unwrap().len(),
            5 + if complete {
                4
            } else if partial {
                3
            } else {
                0
            }
        );
    }
}

#[test]
fn partial_delivery_and_cancellation_retry_only_missing_recipients() {
    let mut reach = ReachTracker::new(LABELS);
    history(
        &[
            Fail, Partial, Cancel, Exhaust, Exhaust, Recover, Cancel, Recover,
        ],
        &mut reach,
    );
    reach.assert_all_reached();
}

#[test]
fn recovery_can_close_an_incomplete_opening_and_rearm_humans() {
    history(
        &[Partial, Recover, Exhaust, Recover],
        &mut ReachTracker::new(LABELS),
    );
}

#[test]
fn generated_episode_histories_preserve_identity_delivery_and_recovery() {
    use hegel::generators as gs;
    let mut reach = ReachTracker::new(LABELS);
    let mut histories = 0;
    hegel::Hegel::new(|case| {
        let length = case.draw(gs::integers::<u8>().min_value(6).max_value(30));
        let actions = (0..length)
            .map(|_| match case.draw(gs::integers::<u8>().max_value(4)) {
                0 => Exhaust,
                1 => Fail,
                2 => Partial,
                3 => Cancel,
                _ => Recover,
            })
            .collect::<Vec<_>>();
        history(&actions, &mut reach);
        histories += 1;
    })
    .settings(hegel::Settings::new().test_cases(300).seed(Some(0x5a15)))
    .run();
    eprintln!("completed {histories} episode histories: {reach:?}");
    assert!(histories >= 300);
    reach.assert_all_reached();
}

#[tokio::test]
async fn pinned_windows_retry_only_the_failed_parent_and_rearm_after_sign_in_or_recovery() {
    let routes = Routes {
        action: Mutex::new(Partial),
        events: Mutex::default(),
        receipts: Mutex::default(),
    };
    let dispatch = ExhaustionDispatch::new(machine(1), routes);
    let scope = ExhaustionScope {
        machine_id: machine(1),
        owner_person_id: machine(3).as_str().parse().unwrap(),
        harness: AccountHarnessKind::Claude,
    };
    let id = AccountProfileId::new_v7(1, [1; 10]);
    let pinned = |seed: u8, reset| Event::SessionPinnedAccountExhausted {
        event_id: AccountRouterHookEventId::new_v7(1, [seed; 10]),
        harness: scope.harness,
        session: SessionRef {
            machine_id: machine(1),
            session_id: "remote".parse().unwrap(),
        },
        owner_person_id: scope.owner_person_id.clone(),
        label: "alpha".to_owned().try_into().unwrap(),
        profile_id: id,
        reason: switchboard_account_contracts::ProfileIneligibilityReason::CreditsBlockedByPolicy,
        load_snapshot: Default::default(),
        reset_at_ms: reset,
        time_until_reset_ms: None,
        failover_headroom_available: true,
        available_siblings: 1,
        observed_at_ms: 1,
    };
    assert!(dispatch.emit(pinned(1, None)).await.is_err());
    assert_eq!(dispatch.routes.receipts.lock().unwrap().len(), 1);
    *dispatch.routes.action.lock().unwrap() = Exhaust;
    dispatch.emit(pinned(1, None)).await.unwrap();
    dispatch.emit(pinned(2, None)).await.unwrap();
    assert_eq!(dispatch.routes.receipts.lock().unwrap().len(), 2);
    dispatch
        .emit(Event::AccountSignedIn {
            profile_id: id,
            harness: scope.harness,
        })
        .await
        .unwrap();
    dispatch.emit(pinned(3, None)).await.unwrap();
    dispatch.emit(pinned(4, Some(500))).await.unwrap();
    assert_eq!(dispatch.routes.receipts.lock().unwrap().len(), 6);
    dispatch
        .emit(Event::PoolRecovered {
            event_id: AccountRouterHookEventId::new_v7(1, [6; 10]),
            episode_id: ExhaustionEpisodeId::new_v7(1, [5; 10]),
            scope: scope.clone(),
            healthy_count: 1,
            observed_at_ms: 2,
        })
        .await
        .unwrap();
    dispatch.emit(pinned(5, Some(500))).await.unwrap();
    assert_eq!(dispatch.routes.receipts.lock().unwrap().len(), 8);
}
