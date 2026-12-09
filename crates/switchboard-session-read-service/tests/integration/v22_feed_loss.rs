//! V22 (`sessions/DEL-23`): the release barrier fails closed on the ticket authority feed. When
//! the Router's feed link is lost, a live follow and every request under a ticket are refused at
//! once, with no advance and no new event; the local owner's own read is untouched. Once the
//! feed is ready again, a new request under a ticket still current is answered.

use std::sync::Arc;

use switchboard_session_calls::{FollowEnd, FollowFrame, FollowStart, SessionCallResponse};
use switchboard_session_ports::VerifiedReadPrincipal;
use switchboard_session_ports::test_support::fixture_feed_epoch;
use switchboard_session_read_service::{ReadConnection, ReadFollow};

use crate::support::{
    Rig, TestSession, body_of, finished, newest_page, next_within_turns, owner, person,
    ticket_reader, workspace,
};
use crate::v22_pages_against_live_writer::follow_from;

/// Scheduler turns a cut follow may take to end; it never needs a new event.
const PROMPT_TURNS: usize = 2_000;

async fn live_follow(
    connection: &ReadConnection,
    reader: &VerifiedReadPrincipal,
    session: &TestSession,
) -> ReadFollow {
    let page = body_of(newest_page(connection, reader, session, 1).await);
    follow_from(
        connection,
        reader,
        session,
        FollowStart::AfterPage {
            history_id: page.history_id,
            as_of: page.as_of,
        },
        1 << 22,
    )
    .await
}

fn is_refused<Body>(response: &SessionCallResponse<Body>) -> bool {
    matches!(response, SessionCallResponse::Ending { .. })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_feed_cuts_every_ticket_read_and_spares_the_local_owner() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let in_a = rig.add_session("in-a", Some(&a), true).await;
    let local = rig.add_session("local", None, true).await;
    rig.save(&in_a, finished("a1", 1, "dunlin in a")).await;
    rig.save(&local, finished("l1", 1, "local only")).await;
    let connection = Arc::new(rig.connect());
    let mut ticket_follow = live_follow(&connection, &reader, &in_a).await;
    let mut owner_follow = live_follow(&connection, &owner(), &local).await;
    assert_eq!(
        next_within_turns(&mut ticket_follow, PROMPT_TURNS).await,
        None,
        "the ticket follow has nothing to send before the loss"
    );

    rig.gate.authority_lost();

    let cut = next_within_turns(&mut ticket_follow, PROMPT_TURNS).await;
    assert!(
        matches!(
            cut,
            Some(FollowFrame::End {
                end: FollowEnd::Refused,
                ..
            })
        ),
        "the ticket follow ends at once on the loss: {cut:?}"
    );
    assert!(
        is_refused(&newest_page(&connection, &reader, &in_a, 5).await),
        "a new request under the ticket is refused while the feed is lost"
    );
    let later = rig.save(&local, finished("l2", 2, "still local")).await;
    let owner_frame = next_within_turns(&mut owner_follow, PROMPT_TURNS).await;
    assert!(
        matches!(owner_frame, Some(FollowFrame::Event { .. })),
        "the local owner's follow carries event {later} on: {owner_frame:?}"
    );
    assert!(
        matches!(
            newest_page(&connection, &owner(), &local, 5).await,
            SessionCallResponse::Ok { .. }
        ),
        "the local owner reads on"
    );

    rig.gate.authority_ready(fixture_feed_epoch());
    assert!(
        matches!(
            newest_page(&connection, &reader, &in_a, 5).await,
            SessionCallResponse::Ok { .. }
        ),
        "a ticket still current reads again once the feed is ready"
    );
}
