use super::*;
use std::{
    future::Future,
    pin::pin,
    sync::Mutex,
    task::{Context, Waker},
};
use switchboard_account_contracts::AccountProfileId;
use tokio::sync::oneshot;

fn key(seed: u8) -> String {
    String::from(AccountProfileId::new_v7(u64::from(seed), [seed; 10]))
}

fn reported(session: &str) -> message_board::SessionRef {
    message_board::SessionRef {
        endpoint: message_board::SessionEndpointRef {
            service_id: message_board::ServiceId::try_from(key(1)).unwrap(),
            endpoint_id: message_board::EndpointId::try_from("claude-local".to_owned()).unwrap(),
        },
        session_id: message_board::SessionId::try_from(session.to_owned()).unwrap(),
    }
}

/// Retirement stops the feed: the observation already running finishes before
/// `stop` returns, and a report still queued behind it is never observed.
#[tokio::test]
async fn retirement_drains_the_observation_in_progress_and_observes_nothing_after() {
    let (reports, received) = unbounded_channel();
    let observed = Arc::new(Mutex::new(Vec::new()));
    let (entered_tx, entered) = oneshot::channel::<()>();
    let (release, released) = oneshot::channel::<()>();
    let mut gate = Some((entered_tx, released));
    let seen = observed.clone();
    let feed = ClaudeUsageFeed::spawn(
        received,
        key(2).parse().unwrap(),
        move |reporter: SessionRef, report: String| {
            let first = gate.take();
            let seen = seen.clone();
            async move {
                if let Some((entered, released)) = first {
                    let _ = entered.send(());
                    let _ = released.await;
                }
                seen.lock().unwrap().push((reporter.session_id, report));
            }
        },
    );
    reports.send((reported("first"), "one".to_owned())).unwrap();
    reports
        .send((reported("second"), "two".to_owned()))
        .unwrap();
    entered.await.unwrap();

    let mut stopping = pin!(feed.stop());
    for _ in 0..8 {
        assert!(
            stopping
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending(),
            "stop returned while an observation was still running"
        );
        tokio::task::yield_now().await;
    }
    assert!(observed.lock().unwrap().is_empty());
    release.send(()).unwrap();
    stopping.await;

    let observed = observed.lock().unwrap().clone();
    assert_eq!(observed.len(), 1, "{observed:?}");
    assert_eq!(String::from(observed[0].0.clone()), "first");
    assert_eq!(observed[0].1, "one");
    // The stopped feed dropped its receiver: nothing more can be queued.
    assert!(
        reports
            .send((reported("third"), "three".to_owned()))
            .is_err()
    );
}
