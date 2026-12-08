//! V22 (S14-02): the multi-fence release barrier. A workspace's epoch or allowance advance
//! cuts that workspace's idle follow, queued frames and prepared replies (a multi-workspace
//! search included) and leaves another workspace's untouched; a ticket-wide revision advance
//! cuts every workspace read under the old ticket, even when a fresh ticket exists.

use std::sync::Arc;

use switchboard_session_calls::{
    FollowEnd, FollowFrame, FollowStart, ReadContractVersion, SearchRequest, SearchSelector,
    SessionCallResponse, SessionReadEnding,
};
use switchboard_session_ports::{FollowFrames, SessionReadPort, VerifiedReadPrincipal};
use switchboard_session_read_service::{ReadConnection, ReadFollow};

use crate::support::{
    FLOORS, Rig, TestSession, body_of, finished, limit, newest_page, person, ticket_reader,
    workspace,
};
use crate::v22_pages_against_live_writer::{follow_from, saved_events_through};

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

fn refused_end(frame: Option<FollowFrame>) -> bool {
    matches!(
        frame,
        Some(FollowFrame::End {
            end: FollowEnd::Refused,
            ..
        })
    )
}

fn refused<Body>() -> SessionCallResponse<Body> {
    SessionCallResponse::Ending {
        ending: SessionReadEnding::Refused,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workspace_revocation_cuts_that_workspace_everywhere_and_leaves_the_other() {
    let rig = Rig::open().await;
    let (a, b) = (workspace(1), workspace(2));
    let reader = ticket_reader(person(2), &[&a, &b]);
    let in_a = rig.add_session("in-a", Some(&a), true).await;
    let in_b = rig.add_session("in-b", Some(&b), true).await;
    rig.save(&in_a, finished("a1", 1, "dunlin in a")).await;
    rig.save(&in_b, finished("b1", 1, "dunlin in b")).await;
    let connection = Arc::new(rig.connect());
    let mut idle_a = live_follow(&connection, &reader, &in_a).await;
    let mut queued_a = live_follow(&connection, &reader, &in_a).await;
    let mut follow_b = live_follow(&connection, &reader, &in_b).await;
    // A frame of A's is queued, not yet taken, when the revocation lands.
    let queued_event = rig.save(&in_a, finished("a2", 2, "queued")).await;

    // Replies prepared before the revocation wait at the barrier.
    let held = rig.gate.release_hold().hold().await;
    let page_a = {
        let (connection, reader, session) = (Arc::clone(&connection), reader.clone(), in_a.clone());
        tokio::spawn(async move { newest_page(&connection, &reader, &session, 5).await })
    };
    let page_b = {
        let (connection, reader, session) = (Arc::clone(&connection), reader.clone(), in_b.clone());
        tokio::spawn(async move { newest_page(&connection, &reader, &session, 5).await })
    };
    let search_both = {
        let (connection, reader, machine_id) =
            (Arc::clone(&connection), reader.clone(), rig.machine_id());
        tokio::spawn(async move {
            connection
                .search(
                    &reader,
                    SearchRequest {
                        machine_id,
                        selector: SearchSelector::Words {
                            words: "dunlin".parse().expect("words"),
                        },
                        limit: limit(10),
                        read_version: ReadContractVersion::FIRST,
                    },
                )
                .await
        })
    };
    rig.gate.release_hold().until_waiting(3).await;
    rig.gate.advance_workspace_auth_epoch(&person(2), &a, 2);
    drop(held);

    assert_eq!(
        page_a.await.expect("task"),
        refused(),
        "a prepared A page is not released"
    );
    assert!(matches!(
        page_b.await.expect("task"),
        SessionCallResponse::Ok { .. }
    ));
    let search = search_both.await.expect("task");
    assert_eq!(
        serde_json::to_string(&search).expect("encode"),
        r#"{"kind":"ending","ending":{"kind":"refused"}}"#,
        "a search that queried A releases no hit, count or truncation"
    );
    assert!(
        refused_end(idle_a.next_frame().await),
        "an idle A follow ends at once"
    );
    let next_a = queued_a.next_frame().await;
    assert!(
        refused_end(next_a.clone()),
        "the queued A frame (event {queued_event}) is not released: {next_a:?}"
    );

    let later_b = rig.save(&in_b, finished("b2", 2, "still flowing")).await;
    assert_eq!(
        saved_events_through(&rig, &mut follow_b, later_b).await,
        vec![(later_b, "still flowing".to_owned())],
        "the same person's B follow is uninterrupted"
    );
    assert_eq!(
        newest_page(&rig.connect(), &reader, &in_a, 5).await,
        refused(),
        "a new request under the stale A grant is refused"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ticket_revision_advance_cuts_every_workspace_read_under_the_old_ticket() {
    let rig = Rig::open().await;
    let (a, b) = (workspace(1), workspace(2));
    let old_ticket = ticket_reader(person(2), &[&a, &b]);
    let fresh_ticket = switchboard_session_ports::test_support::workspace_ticket_reader(
        person(2),
        switchboard_session_ports::TicketAuthorityFloors {
            person_revision: FLOORS.person_revision + 1,
            ..FLOORS
        },
        vec![
            switchboard_session_ports::test_support::read_grant(a.clone(), 1, 1),
            switchboard_session_ports::test_support::read_grant(b.clone(), 1, 1),
        ],
    )
    .expect("mint");
    let in_a = rig.add_session("in-a", Some(&a), true).await;
    let in_b = rig.add_session("in-b", Some(&b), true).await;
    rig.save(&in_a, finished("a1", 1, "one")).await;
    rig.save(&in_b, finished("b1", 1, "one")).await;
    let connection = Arc::new(rig.connect());
    let mut follow_a = live_follow(&connection, &old_ticket, &in_a).await;
    let mut follow_b = live_follow(&connection, &old_ticket, &in_b).await;
    rig.save(&in_b, finished("b2", 2, "queued for b")).await;

    let held = rig.gate.release_hold().hold().await;
    let pages: Vec<_> = [in_a.clone(), in_b.clone()]
        .into_iter()
        .map(|session| {
            let (connection, reader) = (Arc::clone(&connection), old_ticket.clone());
            tokio::spawn(async move { newest_page(&connection, &reader, &session, 5).await })
        })
        .collect();
    rig.gate.release_hold().until_waiting(2).await;
    rig.gate
        .advance_person_revision(&person(2), FLOORS.person_revision + 1);
    drop(held);

    for page in pages {
        assert_eq!(page.await.expect("task"), refused());
    }
    assert!(refused_end(follow_a.next_frame().await));
    assert!(
        refused_end(follow_b.next_frame().await),
        "B's queued frame is cut too"
    );
    assert!(
        matches!(
            newest_page(&rig.connect(), &fresh_ticket, &in_a, 5).await,
            SessionCallResponse::Ok { .. }
        ),
        "a fresh ticket at the new revision reads again; the old reads stay cut"
    );

    rig.gate
        .advance_organization_revision(FLOORS.organization_revision + 1);
    assert_eq!(
        newest_page(&rig.connect(), &fresh_ticket, &in_b, 5).await,
        refused()
    );
}
