//! How long a start is waited for, when it is tried again, and who hears how it ended.
use super::*;

/// A worker that needs a day is slow, not broken: one start, no second program, and the
/// create that waited gets it.
#[tokio::test]
async fn a_start_that_needs_a_day_is_waited_for() {
    let rig = Rig::new();
    let released = Arc::new(tokio::sync::Notify::new());
    rig.spawner.plans([Plan::StartsWhen(released.clone())]);
    *rig.accounts.next.lock().unwrap() = profile(2);
    let mut create = Box::pin(rig.begin_create());
    assert!(futures_poll(create.as_mut()).is_pending());
    rig.spawner.asked_at_least(1).await;
    rig.clock.advance(DAY).unwrap();
    assert!(futures_poll(create.as_mut()).is_pending());
    released.notify_one();
    create.await.unwrap();
    assert_eq!(*rig.spawner.asked.borrow(), 1);
}

/// Giving up ends the wait at once. The start goes on, and the next caller joins it.
#[tokio::test]
async fn a_caller_that_gives_up_leaves_the_start_to_the_next_one() {
    let rig = Rig::new();
    let released = Arc::new(tokio::sync::Notify::new());
    rig.spawner.plans([Plan::StartsWhen(released.clone())]);
    *rig.accounts.next.lock().unwrap() = profile(2);
    let mut given_up = Box::pin(rig.begin_create());
    assert!(futures_poll(given_up.as_mut()).is_pending());
    rig.spawner.asked_at_least(1).await;
    assert_eq!(rig.load(), 1);
    drop(given_up);
    assert_eq!(rig.load(), 0, "the reservation is released at once");
    let mut next = Box::pin(rig.begin_create());
    assert!(futures_poll(next.as_mut()).is_pending());
    released.notify_one();
    next.await.unwrap();
    assert_eq!(*rig.spawner.asked.borrow(), 1);
}

#[tokio::test]
async fn a_worker_that_fails_four_times_and_then_starts_serves_the_waiting_create() {
    let rig = Rig::new();
    rig.spawner
        .plans([1, 2, 3, 4].map(|_| Plan::Fails("no such model")));
    *rig.accounts.next.lock().unwrap() = profile(2);
    let mut create = Box::pin(rig.begin_create());
    assert!(futures_poll(create.as_mut()).is_pending());
    for seconds in [1, 2, 4, 8] {
        rig.start_pauses_for(Duration::from_secs(seconds)).await;
        assert!(futures_poll(create.as_mut()).is_pending());
        rig.clock.advance(Duration::from_secs(seconds)).unwrap();
    }
    create.await.unwrap();
    assert_eq!(*rig.spawner.asked.borrow(), 5);
}

/// The fifth failure answers everyone who waits with the program's own reason. The next
/// call tries again, and nothing tries by itself.
#[tokio::test]
async fn five_failed_starts_answer_with_the_programs_reason() {
    let rig = Rig::new();
    rig.spawner
        .plans([1, 2, 3, 4, 5].map(|_| Plan::Fails("no such model")));
    *rig.accounts.next.lock().unwrap() = profile(2);
    let mut first = Box::pin(rig.begin_create());
    let mut second = Box::pin(rig.begin_create());
    assert!(futures_poll(first.as_mut()).is_pending());
    assert!(futures_poll(second.as_mut()).is_pending());
    for seconds in [1, 2, 4, 8] {
        rig.start_pauses_for(Duration::from_secs(seconds)).await;
        rig.clock.advance(Duration::from_secs(seconds)).unwrap();
    }
    for create in [first, second] {
        let message = create.await.err().unwrap().to_string();
        assert!(
            message.contains("Claude could not start: no such model"),
            "{message}"
        );
        assert!(message.contains("try again"), "{message}");
    }
    assert_eq!(rig.load(), 0);
    rig.clock.advance(DAY).unwrap();
    assert_eq!(*rig.spawner.asked.borrow(), 5);
    rig.begin_create().await.unwrap();
    assert_eq!(*rig.spawner.asked.borrow(), 6);
}

/// An account that needs a sign-in, or a missing program, is not tried five times.
#[tokio::test]
async fn a_refused_start_answers_at_once() {
    let rig = Rig::new();
    rig.spawner.plans([Plan::Refuses]);
    *rig.accounts.next.lock().unwrap() = profile(2);
    let message = rig.begin_create().await.err().unwrap().to_string();
    assert_eq!(message, "sign in again");
    assert_eq!(*rig.spawner.asked.borrow(), 1);
}

/// Closing ends the pause between two starts, and `finish_starts` waits for that end.
#[tokio::test]
async fn closing_the_pool_ends_a_pause_between_starts() {
    let rig = Rig::new();
    rig.spawner.plans([Plan::Fails("no such model")]);
    *rig.accounts.next.lock().unwrap() = profile(2);
    let mut create = Box::pin(rig.begin_create());
    assert!(futures_poll(create.as_mut()).is_pending());
    rig.start_pauses_for(Duration::from_secs(1)).await;
    rig.pool.close();
    rig.pool.finish_starts().await;
    assert!(matches!(
        create.await.map(|_| ()),
        Err(WorkerPoolError::ShuttingDown(_))
    ));
    assert_eq!(*rig.spawner.asked.borrow(), 1);
}
