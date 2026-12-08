use super::*;
use collaboration_protocol::{EndpointId, EndpointRef, SessionId, UuidIdentity};

fn target(session: &str) -> SessionRef {
    SessionRef {
        endpoint: EndpointRef {
            service_id: UuidIdentity::try_from("019ac1b0-0000-7000-8000-0000000000aa".to_owned())
                .unwrap(),
            endpoint_id: EndpointId::try_from("claude-local".to_owned()).unwrap(),
        },
        session_id: SessionId::try_from(session.to_owned()).unwrap(),
    }
}

fn title(text: &str) -> SessionTitle {
    text.parse().unwrap()
}

/// A lane task as the producer runs one while its title is in flight: the
/// send is never answered, so only retirement ends it, and it then reports
/// that it finished.
fn run_lane_in_flight(
    lanes: &TitleLanes,
    target: SessionRef,
    opened: OpenedLane,
) -> tokio::task::JoinHandle<()> {
    let lanes = lanes.clone();
    tokio::spawn(async move {
        let OpenedLane { id, retired, .. } = opened;
        tokio::select! {
            biased;
            () = retired.cancelled() => {}
            () = std::future::pending::<()>() => {}
        }
        lanes.finish(&target, id);
    })
}

/// The producer's lane once Central has settled the newest title it read:
/// it leaves if it is caught up, and its task wrapper reports the return.
/// Returns the title it sent and whether it left.
fn send_newest_then_leave(
    lanes: &TitleLanes,
    target: &SessionRef,
    opened: &mut OpenedLane,
) -> (SessionTitle, bool) {
    let sent = opened.titles.borrow_and_update().clone();
    let left = lanes.finish_if_caught_up(target, opened.id, &opened.titles);
    if left {
        lanes.finish(target, opened.id);
    }
    (sent, left)
}

#[tokio::test]
async fn a_caught_up_lane_leaves_at_once_and_keeps_nothing() {
    // Arrange
    let lanes = TitleLanes::default();
    let stopped = CancellationToken::new();
    let running = lanes.running_tasks();
    let session = target("idle");
    let mut opened = lanes.offer(&session, title("Only"), &stopped).unwrap();
    assert_eq!(*running.borrow(), 1);

    // Act: Central settles the one title; nothing newer arrives.
    let (sent, left) = send_newest_then_leave(&lanes, &session, &mut opened);

    // Assert: no task, no entry, and the next title opens a new lane.
    assert_eq!(sent, title("Only"));
    assert!(left);
    assert!(!lanes.has_lane(&session));
    assert_eq!(*running.borrow(), 0);
    let next = lanes.offer(&session, title("Later"), &stopped).unwrap();
    assert_ne!(next.id, opened.id);
    assert_eq!(*next.titles.borrow(), title("Later"));
}

#[tokio::test]
async fn a_title_offered_before_the_lane_leaves_keeps_the_lane_and_is_sent() {
    // Arrange: the lane has read its first title and is settling it.
    let lanes = TitleLanes::default();
    let stopped = CancellationToken::new();
    let session = target("busy");
    let mut opened = lanes.offer(&session, title("First"), &stopped).unwrap();
    let first = opened.titles.borrow_and_update().clone();

    // Act: a newer title arrives before the lane checks whether it is done.
    assert!(lanes.offer(&session, title("Second"), &stopped).is_none());
    let left = lanes.finish_if_caught_up(&session, opened.id, &opened.titles);

    // Assert: the lane stays and sends the newer title, then leaves.
    assert_eq!(first, title("First"));
    assert!(!left, "a waiting title keeps the lane");
    assert!(lanes.has_lane(&session));
    assert_eq!(
        send_newest_then_leave(&lanes, &session, &mut opened),
        (title("Second"), true),
        "the lane sends the newer title, then has nothing left"
    );
    assert!(!lanes.has_lane(&session));
    assert_eq!(*lanes.running_tasks().borrow(), 0);
}

#[tokio::test]
async fn retiring_a_lane_with_a_title_in_flight_stops_its_task_and_forgets_it() {
    // Arrange: one titled session whose lane is waiting on Central.
    let lanes = TitleLanes::default();
    let stopped = CancellationToken::new();
    let running = lanes.running_tasks();
    let session = target("titled");
    let opened = lanes.offer(&session, title("First"), &stopped).unwrap();
    let first_lane = opened.id;
    let task = run_lane_in_flight(&lanes, session.clone(), opened);
    assert!(
        lanes.offer(&session, title("Second"), &stopped).is_none(),
        "a running lane takes the newer title"
    );
    assert_eq!(*running.borrow(), 1);

    // Act: the registration ends; Central never answers.
    lanes.retire(&session);

    // Assert: the task returns and nothing of the lane is kept.
    task.await.unwrap();
    assert!(!lanes.has_lane(&session));
    assert_eq!(*running.borrow(), 0);
    assert!(!stopped.is_cancelled(), "only the one session's lane stops");
    // A later lane for the session is new, and the old lane's late finish
    // leaves it alone.
    let reopened = lanes.offer(&session, title("Third"), &stopped).unwrap();
    assert_ne!(reopened.id, first_lane);
    lanes.finish(&session, first_lane);
    assert!(lanes.has_lane(&session));
}

#[tokio::test]
async fn a_lane_that_ends_on_its_own_keeps_no_entry() {
    let lanes = TitleLanes::default();
    let stopped = CancellationToken::new();
    let session = target("stopped-by-central");
    let opened = lanes.offer(&session, title("Only"), &stopped).unwrap();

    lanes.finish(&session, opened.id);

    assert!(!lanes.has_lane(&session));
    assert_eq!(*lanes.running_tasks().borrow(), 0);
}

#[tokio::test]
async fn stopping_the_producer_stops_every_lane() {
    let lanes = TitleLanes::default();
    let stopped = CancellationToken::new();
    let tasks: Vec<_> = ["one", "two"]
        .into_iter()
        .map(|name| {
            let session = target(name);
            let opened = lanes.offer(&session, title(name), &stopped).unwrap();
            run_lane_in_flight(&lanes, session, opened)
        })
        .collect();

    stopped.cancel();

    for task in tasks {
        task.await.unwrap();
    }
    assert_eq!(*lanes.running_tasks().borrow(), 0);
    assert!(!lanes.has_lane(&target("one")) && !lanes.has_lane(&target("two")));
}
