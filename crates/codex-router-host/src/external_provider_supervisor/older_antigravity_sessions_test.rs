use super::*;
use futures_util::FutureExt;

const SESSION: &str = "older";

/// The load asks for the session's account, so it has a place from the start. Only a load
/// that worked keeps it, and a failed reload leaves an open session open.
#[test]
fn a_failed_load_leaves_no_place_and_an_open_session_keeps_its_own() {
    let sessions = Arc::new(PlacedSessions::default());
    let account = Uuid::now_v7();
    let failed = sessions.begin_load(SESSION.to_owned(), account);
    assert_eq!(sessions.account(SESSION), Some(account));
    drop(failed);
    assert_eq!(sessions.account(SESSION), None);

    sessions.begin_load(SESSION.to_owned(), account)().unwrap();
    assert_eq!(sessions.account(SESSION), Some(account));
    drop(sessions.begin_load(SESSION.to_owned(), account));
    assert_eq!(sessions.account(SESSION), Some(account));

    let closed_meanwhile = sessions.begin_load(SESSION.to_owned(), account);
    assert!(sessions.close(SESSION));
    closed_meanwhile().unwrap();
    assert_eq!(sessions.account(SESSION), None);
}

/// Records that cannot be written hold the stop until the Host says stop, and then they
/// end instead of running on without anybody.
#[tokio::test]
async fn records_that_cannot_be_written_end_when_the_host_says_stop() {
    let records = LastRecords::default();
    let ended = Arc::new(AtomicBool::new(false));
    let writing = ended.clone();
    records.write(|stop_now| async move {
        stop_now.cancelled().await;
        writing.store(true, Ordering::Release);
    });
    let stop_now = CancellationToken::new();
    let mut finish = Box::pin(records.finish(&stop_now));
    assert!(finish.as_mut().now_or_never().is_none());
    assert!(!ended.load(Ordering::Acquire));
    stop_now.cancel();
    finish.await;
    assert!(ended.load(Ordering::Acquire));
}
