//! A program that loads its sessions by itself: a session takes its place without a ticket.
use super::*;

async fn placed(rig: &Rig, session: &SessionRef) -> PlacedWork<Door> {
    try_placed(rig, session).await.unwrap()
}
async fn try_placed(rig: &Rig, session: &SessionRef) -> Result<PlacedWork<Door>, WorkerPoolError> {
    let model = PinnedModelLimit::WindowsOnly;
    rig.pool
        .ensure_placed(session, profile(2), rig.spawner.clone(), model)
        .await
}

/// Two callers at once start one worker, share it, and leave one place with one load.
#[tokio::test]
async fn two_callers_at_once_share_one_place_and_one_load() {
    let rig = Rig::new();
    let released = Arc::new(tokio::sync::Notify::new());
    rig.spawner.plans([Plan::StartsWhen(released.clone())]);
    let saved = session("saved");
    let mut one = Box::pin(placed(&rig, &saved));
    let mut two = Box::pin(placed(&rig, &saved));
    assert!(futures_poll(one.as_mut()).is_pending());
    assert!(futures_poll(two.as_mut()).is_pending());
    released.notify_one();
    let (one, two) = tokio::join!(one, two);
    assert!(Arc::ptr_eq(&one.door.live, &two.door.live));
    assert_eq!(*rig.spawner.asked.borrow(), 1);
    assert_eq!(rig.active(), std::slice::from_ref(&saved));
    assert_eq!(rig.load(), 1, "the second load ended unused");
    // It has its place now, and is only admitted there.
    placed(&rig, &saved).await;
    assert_eq!((rig.load(), *rig.spawner.asked.borrow()), (1, 1));
    rig.pool.close_session(&saved);
    assert_eq!(rig.load(), 0);
}

/// Its worker died: the next work places the session on the next worker of the same account.
#[tokio::test]
async fn a_session_whose_worker_died_is_placed_again_on_its_account() {
    let rig = Rig::new();
    let saved = session("saved");
    let first = placed(&rig, &saved).await;
    first.door.kill();
    let (_, gone) = rig.pool.on_worker_exited(profile(2), first.epoch).unwrap();
    gone.report();
    assert_eq!(rig.load(), 0);
    rig.clock.advance(PAUSE_AFTER_EXIT).unwrap();
    let second = placed(&rig, &saved).await;
    assert_ne!(second.epoch, first.epoch);
    assert_eq!(rig.load(), 1);
    assert!(rig.boot.is_live(), "the other account's worker");
}

/// A message can reach a new session before its create settled. The session keeps that place,
/// and holds one load.
#[tokio::test]
async fn a_create_keeps_the_place_a_message_took() {
    let rig = Rig::new();
    let named = session("named");
    *rig.accounts.next.lock().unwrap() = profile(2);
    let (door, ticket) = rig.begin_create().await.unwrap();
    let message = placed(&rig, &named).await;
    assert!(Arc::ptr_eq(&door.live, &message.door.live));
    ticket.settle_live(&named).await.unwrap();
    assert_eq!(rig.load(), 1);
    assert_eq!(rig.active(), std::slice::from_ref(&named));
    assert_eq!(*rig.accounts.settled.lock().unwrap(), [named]);

    let quiet = session("quiet");
    let (_, ticket) = rig.begin_create().await.unwrap();
    ticket.settle_live(&quiet).await.unwrap();
    assert_eq!(rig.load(), 2);
    rig.pool
        .admit_dispatch(&quiet, PinnedModelLimit::WindowsOnly)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_create_whose_worker_died_has_no_place() {
    let rig = Rig::new();
    let named = session("named");
    let (_, ticket) = rig.begin_create().await.unwrap();
    rig.pool.on_worker_exited(profile(1), rig.boot_epoch);
    let lost = ticket.settle_live(&named).await;
    assert!(matches!(lost, Err(WorkerPoolError::WorkerExited(_))));
    assert_eq!(rig.load(), 0);
    assert!(rig.active().is_empty());
    assert_eq!(*rig.accounts.settled.lock().unwrap(), [named]);
}

#[tokio::test]
async fn work_on_an_account_that_signs_in_or_is_closed_is_refused() {
    let rig = Rig::new();
    let saved = session("saved");
    rig.accounts.closed.lock().unwrap().push(profile(2));
    assert!(matches!(
        try_placed(&rig, &saved).await,
        Err(WorkerPoolError::Accounts(_))
    ));
    rig.accounts.closed.lock().unwrap().clear();
    rig.pool.state().signing_in.insert(profile(2));
    assert!(matches!(
        try_placed(&rig, &saved).await,
        Err(WorkerPoolError::SigningIn(_))
    ));
    assert_eq!((rig.load(), *rig.spawner.asked.borrow()), (0, 0));
}

/// The program ended by itself, and what is left of it is still being cleared away. Neither
/// a new program nor a new login comes near its folder before that is over.
#[tokio::test]
async fn an_account_waits_until_its_ended_program_is_really_gone() {
    let rig = Rig::new();
    let saved = session("saved");
    let first = placed(&rig, &saved).await;
    let epoch = first.epoch;
    first.door.kill();
    drop(first);
    let (_, gone) = rig.pool.on_worker_exited(profile(2), epoch).unwrap();
    rig.clock.advance(PAUSE_AFTER_EXIT).unwrap();
    let mut next = Box::pin(placed(&rig, &saved));
    assert!(futures_poll(next.as_mut()).is_pending());
    tokio::task::yield_now().await;
    assert_eq!(*rig.spawner.asked.borrow(), 1, "the old program still ends");
    // Another account is not held up.
    rig.create(1, "elsewhere").await;
    gone.report();
    next.await;
    assert_eq!(*rig.spawner.asked.borrow(), 2);
}
