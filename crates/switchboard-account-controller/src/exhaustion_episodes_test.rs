use super::*;
use std::task::{Context, Poll, Waker};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountRouterHookEventId, CredentialClass,
};

#[derive(Default)]
struct Hooks {
    events: Mutex<Vec<Event>>,
    block: std::sync::atomic::AtomicBool,
    fail: std::sync::atomic::AtomicBool,
}
use std::sync::atomic::Ordering::SeqCst;
impl AccountRouterHookPort for Hooks {
    async fn emit(&self, event: Event) -> Result<(), AdapterPortError> {
        self.events.lock().unwrap().push(event);
        std::future::poll_fn(|_| {
            if self.block.load(SeqCst) {
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        })
        .await;
        if self.fail.load(SeqCst) {
            Err(AdapterPortError::Unavailable)
        } else {
            Ok(())
        }
    }
}

#[tokio::test]
async fn overlap_confirms_once_and_failed_or_cancelled_close_restores_exact_receipt() {
    for failed_open in [false, true] {
        let hooks = Hooks::default();
        let tracker = ExhaustionEpisodeTracker::default();
        let id = ExhaustionEpisodeId::new_v7(42, [1; 10]);
        let scope = ExhaustionScope {
            machine_id: String::from(id).parse().unwrap(),
            harness: AccountHarnessKind::Claude,
            eligibility: CredentialClass::Personal {
                owner_person_id: String::from(id).parse().unwrap(),
            },
        };
        let event_id = AccountRouterHookEventId::new_v7(42, [2; 10]);
        let open = |_: Option<ExhaustionEpisodeId>| {
            Ok(Some(Event::AllAccountsExhausted {
                scope: scope.clone(),
                event_id,
                episode_id: id,
                observed_at_ms: 42,
                per_profile_breakdowns: vec![],
                load_snapshot: vec![],
                earliest_reset_at_ms: None,
                time_until_earliest_reset_ms: None,
                affected_sessions: vec![],
            }))
        };
        let close = |current: Option<ExhaustionEpisodeId>| {
            Ok(current.map(|episode_id| Event::PoolRecovered {
                scope: scope.clone(),
                event_id,
                episode_id,
                healthy_count: 1,
                observed_at_ms: 50,
            }))
        };
        let mut cx = Context::from_waker(Waker::noop());
        hooks.block.store(true, SeqCst);
        hooks.fail.store(failed_open, SeqCst);
        {
            let mut first = std::pin::pin!(tracker.dispatch(&scope, &hooks, open));
            assert!(first.as_mut().poll(&mut cx).is_pending());
            assert_eq!(tracker.state_tag(&scope), Tag::Opening);
            assert_eq!(tracker.dispatch(&scope, &hooks, open).await, Ok(()));
            assert_eq!(hooks.events.lock().unwrap().len(), 1);
            hooks.block.store(false, SeqCst);
            assert_eq!(
                first.await,
                if failed_open {
                    Err(AdapterPortError::Unavailable)
                } else {
                    Ok(())
                }
            );
        }
        let ep = ExhaustionEpisode {
            episode_id: id,
            opened_at_ms: 42,
        };
        let expected = if failed_open {
            State::RetryOpening(ep)
        } else {
            State::Exhausted(ep)
        };
        let receipt = || tracker.states.lock().unwrap()[&scope];
        assert_eq!(receipt(), expected);
        hooks.fail.store(true, SeqCst);
        assert_eq!(
            tracker.dispatch(&scope, &hooks, close).await,
            Err(AdapterPortError::Unavailable)
        );
        assert_eq!(receipt(), expected);
        hooks.block.store(true, SeqCst);
        {
            let mut pending = std::pin::pin!(tracker.dispatch(&scope, &hooks, close));
            assert!(pending.as_mut().poll(&mut cx).is_pending());
            assert_eq!(tracker.state_tag(&scope), Tag::Closing);
            assert_eq!(tracker.dispatch(&scope, &hooks, close).await, Ok(()));
        }
        assert_eq!(receipt(), expected);
        hooks.block.store(false, SeqCst);
        hooks.fail.store(false, SeqCst);
        tracker.dispatch(&scope, &hooks, close).await.unwrap();
        assert_eq!(tracker.state_tag(&scope), Tag::Available);
        let events = hooks.events.lock().unwrap();
        assert_eq!(events.len(), 4);
        assert!(
            events[1..]
                .iter()
                .all(|e| matches!(e,Event::PoolRecovered{episode_id,..} if *episode_id==id))
        );
    }
}
