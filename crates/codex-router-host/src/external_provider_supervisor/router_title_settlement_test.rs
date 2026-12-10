//! `session-stream/DEL-15` R75 at the title producer, over a real Tokio Central and an enrolled
//! Mac: publishing the Router's own title answers `Ok` only once Central stores it, and an
//! error whenever Central has not settled it, so its publisher keeps it owed.
//!
//! Waits are bounded by attempts, never by wall-clock time.

use std::sync::Arc;

use switchboard_session_registration::{
    RouterTitlePublishError, TitleProjectionStop, TitleUpdateNotAnswered,
};

use super::router_title_central_fixture::{TitleCentral, stored, title_producer, untitled};

const DOWN_TITLE: &str = "Named while Central was unreachable";
const UP_TITLE: &str = "Named once Central was back";
const PENDING_TITLE: &str = "Named while the registration was being saved";
/// Scheduler turns before a publish must be waiting on its lane.
const LANE_OPEN_ATTEMPTS: usize = 10_000;

/// Oracle: R75 — the Router's title is settled only by Central's answer. With the work link
/// up the publish is `Ok` and Central stores exactly that title; with the link down the
/// publish is an error and Central keeps the title it had. A session Central has no record
/// of, and one this Router holds no registration for, are errors too.
#[tokio::test]
async fn a_router_title_is_ok_only_once_central_stores_it() {
    // Arrange
    let mut fixture = TitleCentral::start(
        "router-title-settled",
        "019f0000-0000-7000-8000-00000000d150",
    )
    .await;
    let store = fixture.open_store().await;
    let supervisor = fixture.supervisor(Arc::clone(&store)).await;
    let (session, central_id) = fixture.register_session(&store, "router-titled").await;
    let unknown = fixture
        .register_unknown_to_central(&store, "router-titled-unknown")
        .await;
    let mut stranger = session.clone();
    stranger.session_id = "router-titled-stranger".to_owned().try_into().unwrap();
    let producer = title_producer(&supervisor);
    let stored_before = fixture.stored_title(&central_id).await;

    // Act 1: the work link is up.
    let while_up = producer.publish_router_title(&session, UP_TITLE).await;
    let stored_while_up = fixture.stored_title(&central_id).await;
    let unknown_to_central = producer.publish_router_title(&unknown, UP_TITLE).await;
    let not_held = producer.publish_router_title(&stranger, UP_TITLE).await;

    // Act 2: the work link is down.
    fixture.take_link_down().await;
    let while_down = producer.publish_router_title(&session, DOWN_TITLE).await;
    let stored_while_down = fixture.stored_title(&central_id).await;

    // Assert
    assert_eq!(stored_before, untitled());
    assert_eq!(while_up, Ok(()));
    assert_eq!(
        stored_while_up,
        stored(UP_TITLE, 1),
        "Central stores the settled title"
    );
    assert_eq!(
        unknown_to_central,
        Err(RouterTitlePublishError::ProjectionStopped(
            TitleProjectionStop::NoSuchSession
        ))
    );
    assert_eq!(not_held, Err(RouterTitlePublishError::NotRegistered));
    assert_eq!(
        while_down,
        Err(RouterTitlePublishError::NotAnswered(
            TitleUpdateNotAnswered::NoLink
        ))
    );
    assert_eq!(
        stored_while_down,
        stored(UP_TITLE, 1),
        "Central never saw the unsettled title"
    );

    supervisor.shutdown().await.unwrap();
    fixture.close().await;
}

/// Oracle: R75 — a publish still waiting when the producer stops (the Router shutting down
/// before Central settled the title) is an error, and so is every publish after it; the old
/// in-memory offer answered `Ok` to both.
#[tokio::test]
async fn a_router_title_the_producer_stopped_before_central_settled_is_an_error() {
    // Arrange: the session's registration is not saved yet, so its lane waits.
    let fixture = TitleCentral::start(
        "router-title-stopped",
        "019f0000-0000-7000-8000-00000000d152",
    )
    .await;
    let store = fixture.open_store().await;
    let supervisor = fixture.supervisor(Arc::clone(&store)).await;
    let (pending, _) = fixture.launch(&store, "router-titled-pending").await;
    let (registered, central_id) = fixture
        .register_session(&store, "router-titled-registered")
        .await;
    let publishing = {
        let supervisor = Arc::clone(&supervisor);
        let pending = pending.clone();
        tokio::spawn(async move {
            title_producer(&supervisor)
                .publish_router_title(&pending, PENDING_TITLE)
                .await
        })
    };
    until_title_lane(&supervisor, &pending).await;

    // Act: the producer stops with that publish waiting, then is asked again.
    supervisor.shutdown().await.unwrap();
    let waiting = publishing.await.unwrap();
    let after_stop = title_producer(&supervisor)
        .publish_router_title(&registered, PENDING_TITLE)
        .await;

    // Assert
    assert_eq!(waiting, Err(RouterTitlePublishError::ProducerStopped));
    assert_eq!(after_stop, Err(RouterTitlePublishError::ProducerStopped));
    assert_eq!(fixture.stored_title(&central_id).await, untitled());
    assert!(!title_producer(&supervisor).has_title_lane(&pending));

    fixture.close().await;
}

/// Waits, bounded by scheduler turns, until `target` has a title lane.
async fn until_title_lane(
    supervisor: &crate::ExternalProviderSupervisor,
    target: &collaboration_protocol::SessionRef,
) {
    for _ in 0..LANE_OPEN_ATTEMPTS {
        if title_producer(supervisor).has_title_lane(target) {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("no title lane opened within {LANE_OPEN_ATTEMPTS} scheduler turns");
}
