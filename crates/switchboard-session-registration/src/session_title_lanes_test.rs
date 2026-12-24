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
        lanes.finish(&target, id, RouterTitlePublishError::ProducerStopped);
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
    let sent = opened.titles.borrow_and_update().title.clone();
    let left = lanes.finish_if_caught_up(target, opened.id, &opened.titles);
    if left {
        lanes.finish(target, opened.id, RouterTitlePublishError::LaneEnded);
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
    assert_eq!(next.titles.borrow().title, title("Later"));
}

#[tokio::test]
async fn a_title_offered_before_the_lane_leaves_keeps_the_lane_and_is_sent() {
    // Arrange: the lane has read its first title and is settling it.
    let lanes = TitleLanes::default();
    let stopped = CancellationToken::new();
    let session = target("busy");
    let mut opened = lanes.offer(&session, title("First"), &stopped).unwrap();
    let first = opened.titles.borrow_and_update().title.clone();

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
    lanes.finish(&session, first_lane, RouterTitlePublishError::LaneEnded);
    assert!(lanes.has_lane(&session));
}

#[tokio::test]
async fn a_lane_that_ends_on_its_own_keeps_no_entry() {
    let lanes = TitleLanes::default();
    let stopped = CancellationToken::new();
    let session = target("stopped-by-central");
    let opened = lanes.offer(&session, title("Only"), &stopped).unwrap();

    lanes.finish(&session, opened.id, RouterTitlePublishError::LaneEnded);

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

#[tokio::test]
async fn a_publisher_hears_only_the_answer_for_offers_the_lane_had_read() {
    // Arrange: the lane read the first title; a second arrived after.
    let lanes = TitleLanes::default();
    let stopped = CancellationToken::new();
    let session = target("published");
    let (opened, mut first) = lanes.offer_awaiting_settlement(&session, title("First"), &stopped);
    let mut opened = opened.unwrap();
    let read = opened.titles.borrow_and_update().offer;
    let (none, mut second) = lanes.offer_awaiting_settlement(&session, title("Second"), &stopped);
    assert!(none.is_none(), "the running lane takes the second title");

    // Act: Central's answer for what the lane read went unanswered.
    let lost = Err(RouterTitlePublishError::NotAnswered(
        crate::TitleUpdateNotAnswered::AnswerLost,
    ));
    lanes.settle_through(&session, opened.id, read, lost);

    // Assert: the first publisher hears it; the second still waits, then
    // hears Central applied the title the lane read next.
    assert_eq!(first.try_recv(), Ok(lost));
    assert_eq!(
        second.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Empty)
    );
    let next = opened.titles.borrow_and_update().offer;
    assert!(next > read);
    lanes.settle_through(&session, opened.id, next, Ok(()));
    assert_eq!(second.try_recv(), Ok(Ok(())));
}

#[tokio::test]
async fn a_lane_that_leaves_without_settling_tells_its_waiting_publishers() {
    // Arrange: three sessions, each with a publisher waiting on its title.
    let lanes = TitleLanes::default();
    let stopped = CancellationToken::new();
    let [retired, ended, left] = ["retired", "ended", "left"].map(target);
    let (_, mut retired_settlement) =
        lanes.offer_awaiting_settlement(&retired, title("Retired"), &stopped);
    let (ended_lane, mut ended_settlement) =
        lanes.offer_awaiting_settlement(&ended, title("Ended"), &stopped);
    let (left_lane, mut left_settlement) =
        lanes.offer_awaiting_settlement(&left, title("Left"), &stopped);
    let mut left_lane = left_lane.unwrap();

    // Act: one registration ends, one lane stops on its own, and one is
    // caught up without Central having stored its title.
    lanes.retire(&retired);
    lanes.finish(
        &ended,
        ended_lane.unwrap().id,
        RouterTitlePublishError::LinkGone,
    );
    drop(left_lane.titles.borrow_and_update());
    assert!(lanes.finish_if_caught_up(&left, left_lane.id, &left_lane.titles));

    // Assert: none is told its title was stored.
    assert_eq!(
        retired_settlement.try_recv(),
        Ok(Err(RouterTitlePublishError::RegistrationEnded))
    );
    assert_eq!(
        ended_settlement.try_recv(),
        Ok(Err(RouterTitlePublishError::LinkGone))
    );
    assert_eq!(
        left_settlement.try_recv(),
        Ok(Err(RouterTitlePublishError::LaneEnded))
    );
}

/// Wrong behavior rejected: ending a renamed session's registration while no lane runs leaves
/// the rename's mark behind, so the session's next registration takes no provider title; or a
/// retired lane's late answer marks the session again.
#[tokio::test]
async fn a_rename_is_forgotten_only_when_the_registration_ends() {
    // Arrange: a renamed session whose lane has settled and left.
    let lanes = TitleLanes::default();
    let stopped = CancellationToken::new();
    let session = target("renamed");
    let (opened, _settlement) =
        lanes.offer_awaiting_settlement(&session, title("Renamed"), &stopped);
    let mut opened = opened.unwrap();
    assert_eq!(
        send_newest_then_leave(&lanes, &session, &mut opened),
        (title("Renamed"), true)
    );
    let refused_while_registered = lanes.offer(&session, title("Provider"), &stopped);

    // Act
    lanes.retire(&session);
    lanes.mark_manual_owned(&session, opened.id);
    let taken_after_retirement = lanes.offer(&session, title("Provider"), &stopped);

    // Assert
    assert!(refused_while_registered.is_none());
    assert_eq!(
        taken_after_retirement.unwrap().titles.borrow().title,
        title("Provider")
    );
}

/// Wrong behavior rejected: a rename retried after its session's registration ended leaves the
/// session marked for as long as the Router runs; or a lane that ends for another reason forgets
/// who named a registered session.
#[tokio::test]
async fn a_rename_for_a_session_that_is_not_registered_leaves_no_mark() {
    // Arrange: an owed rename offered again after its registration ended, and one still
    // registered.
    let lanes = TitleLanes::default();
    let stopped = CancellationToken::new();
    let [ended, registered] = ["ended", "registered"].map(target);
    lanes.retire(&ended);
    let (ended_lane, mut ended_settlement) =
        lanes.offer_awaiting_settlement(&ended, title("Owed"), &stopped);
    let (registered_lane, _settlement) =
        lanes.offer_awaiting_settlement(&registered, title("Renamed"), &stopped);

    // Act
    lanes.finish(
        &ended,
        ended_lane.unwrap().id,
        RouterTitlePublishError::NotRegistered,
    );
    lanes.finish(
        &registered,
        registered_lane.unwrap().id,
        RouterTitlePublishError::LinkGone,
    );

    // Assert
    assert_eq!(
        ended_settlement.try_recv(),
        Ok(Err(RouterTitlePublishError::NotRegistered))
    );
    assert_eq!(lanes.table().manual_owned, HashSet::from([registered]));
}
