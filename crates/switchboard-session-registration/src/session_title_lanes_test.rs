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

/// A lane task as the producer runs one: it waits for a newer title until
/// it is retired, then reports that it finished.
fn run_lane(
    lanes: &TitleLanes,
    target: SessionRef,
    opened: OpenedLane,
) -> tokio::task::JoinHandle<()> {
    let lanes = lanes.clone();
    tokio::spawn(async move {
        let OpenedLane {
            id,
            mut titles,
            retired,
        } = opened;
        loop {
            tokio::select! {
                biased;
                () = retired.cancelled() => break,
                changed = titles.changed() => if changed.is_err() { break },
            }
        }
        lanes.finish(&target, id);
    })
}

#[tokio::test]
async fn retiring_a_titled_session_stops_its_task_and_forgets_its_lane() {
    // Arrange: one titled session with a lane waiting for its next title.
    let lanes = TitleLanes::default();
    let stopped = CancellationToken::new();
    let running = lanes.running_tasks();
    let session = target("titled");
    let opened = lanes.offer(&session, title("First"), &stopped).unwrap();
    let first_lane = opened.id;
    let task = run_lane(&lanes, session.clone(), opened);
    assert!(
        lanes.offer(&session, title("Second"), &stopped).is_none(),
        "a running lane takes the newer title"
    );
    assert_eq!(*running.borrow(), 1);

    // Act: the registration ends; no further title arrives.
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
            run_lane(&lanes, session, opened)
        })
        .collect();

    stopped.cancel();

    for task in tasks {
        task.await.unwrap();
    }
    assert_eq!(*lanes.running_tasks().borrow(), 0);
    assert!(!lanes.has_lane(&target("one")) && !lanes.has_lane(&target("two")));
}
