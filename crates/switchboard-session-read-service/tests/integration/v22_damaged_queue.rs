//! A damaged waiting row is left out of what readers see. It closes neither its session nor
//! any other, before and after startup repair.
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_session_calls::{
    FollowFrame, FollowStart, ReadContractVersion, SearchRequest, SearchResponse, SearchSelector,
    SessionCallResponse, SessionPosition, WaitingPromptState,
};
use switchboard_session_log::WaitingState;
use switchboard_session_payloads::SessionEventPayload;
use switchboard_session_ports::{FollowFrames, SessionReadPort};

use crate::support::{Rig, TestSession, finished, limit, newest_page, owner, reply};
use crate::v22_pages_against_live_writer::follow_from;
use crate::v22_pinned_queue::first_entry;
use crate::v29_receipts_to_readers::{QUEUED, queued_prompt, queued_prompt_at};

async fn point_waiting_row_at(rig: &Rig, from: &str, to: &str) {
    let mut db =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(rig.log_path()))
            .await
            .expect("existing fixture file");
    let result = sqlx::query(
        "UPDATE session_waiting_prompts SET queued_event_id = ? \
         WHERE request_id = ? AND queued_event_id = ?",
    )
    .bind(to)
    .bind(QUEUED)
    .bind(from)
    .execute(&mut db)
    .await
    .expect("redirect one waiting row");
    assert_eq!(result.rows_affected(), 1);
    db.close().await.expect("close fixture connection");
}

async fn expect_left_out(rig: &Rig, session: &TestSession) {
    let response = newest_page(&rig.connect(), &owner(), session, 10).await;
    let SessionCallResponse::Ok {
        body,
        waiting_prompts,
        ..
    } = response
    else {
        panic!("a damaged row must not close its session: {response:?}");
    };
    assert_eq!(body.items, [reply("first", 1, "original")]);
    assert_eq!(waiting_prompts, []);
}

async fn read_other_session(rig: &Rig, session: &TestSession, request: &str) {
    let reader = owner();
    let connection = rig.connect();
    let SessionCallResponse::Ok {
        body: page,
        waiting_prompts,
        ..
    } = newest_page(&connection, &reader, session, 10).await
    else {
        panic!("the other session must still answer");
    };
    assert_eq!(page.items, [reply("healthy", 1, "heron")]);
    let [waiting] = waiting_prompts.as_slice() else {
        panic!("missing or duplicated waiting prompt");
    };
    assert_eq!(waiting.request_id.as_str(), request);
    assert_eq!(waiting.preview.text(), "healthy prompt");
    assert_eq!(waiting.display_alias.as_deref(), Some("healthy row"));
    assert_eq!(waiting.state, WaitingPromptState::Paused);
    assert_eq!(waiting.version.get(), 2);

    let search = connection
        .search(
            &reader,
            SearchRequest {
                side_lease_id: None,
                machine_id: rig.machine_id(),
                selector: SearchSelector::Words {
                    words: "heron".parse().expect("words"),
                },
                limit: limit(10),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await;
    let SearchResponse::Ok { body } = search else {
        panic!("search must still answer");
    };
    let [hit] = body.hits.as_slice() else {
        panic!("expected exactly one hit")
    };
    assert_eq!(hit.address, session.address);
    assert_eq!(hit.hit.history_id, page.history_id);
    assert_eq!(hit.hit.item_id.as_str(), "healthy");

    let mut follow = follow_from(
        &connection,
        &reader,
        session,
        FollowStart::AfterPage {
            history_id: page.history_id.clone(),
            as_of: page.as_of,
        },
        1 << 20,
    )
    .await;
    let saved = rig
        .save(session, finished("next", 2, "still readable"))
        .await;
    let Some(FollowFrame::Event {
        position: SessionPosition::SavedHistory { history_id, event },
        record,
        ..
    }) = follow.next_frame().await
    else {
        panic!("missing live event")
    };
    assert_eq!(history_id, page.history_id);
    assert_eq!(event.get(), saved);
    assert!(matches!(record.payload, SessionEventPayload::Item { item }
        if *item == reply("next", 2, "still readable")));
}

#[tokio::test]
async fn one_damaged_waiting_row_is_left_out_until_it_is_repaired() {
    let rig = Rig::open().await;
    let first = rig.add_session("first", None, true).await;
    let other = rig.add_session("other", None, true).await;
    // Both events name the same request, so the bad pointer fails on the event kind.
    rig.save_command(
        &first,
        QUEUED,
        vec![finished("first", 1, "original"), queued_prompt()],
    )
    .await;
    let other_request = rig.writer.mint_event_id();
    rig.save(&other, finished("healthy", 1, "heron")).await;
    rig.save_command(
        &other,
        other_request.as_str(),
        vec![queued_prompt_at(
            1,
            "healthy prompt",
            "healthy row",
            WaitingState::Queued,
        )],
    )
    .await;
    let SessionCallResponse::Ok {
        body: before,
        waiting_prompts,
        ..
    } = newest_page(&rig.connect(), &owner(), &first, 10).await
    else {
        panic!("first session must answer before damage")
    };
    assert_eq!(before.items, [reply("first", 1, "original")]);
    assert_eq!(
        waiting_prompts,
        [first_entry(1, WaitingPromptState::Queued)]
    );
    let head = rig
        .writer
        .head(&first.key)
        .await
        .expect("head")
        .expect("log");
    let events = rig
        .writer
        .events_after(&head.history_id, 0, 3)
        .await
        .expect("events");
    let [item, queued] = events.as_slice() else {
        panic!("expected item and queue events")
    };

    point_waiting_row_at(&rig, queued.event_id.as_str(), item.event_id.as_str()).await;
    expect_left_out(&rig, &first).await;
    let rig = rig.restart(true).await;
    expect_left_out(&rig, &first).await;
    read_other_session(&rig, &other, other_request.as_str()).await;

    point_waiting_row_at(&rig, item.event_id.as_str(), queued.event_id.as_str()).await;
    let SessionCallResponse::Ok {
        body: restored,
        waiting_prompts,
        ..
    } = newest_page(&rig.connect(), &owner(), &first, 10).await
    else {
        panic!("first session must answer after repair")
    };
    assert_eq!(restored.history_id, before.history_id);
    assert_eq!(restored.items, before.items);
    assert_eq!(restored.as_of.get(), before.as_of.get() + 1);
    let mut expected = first_entry(2, WaitingPromptState::Paused);
    expected.reason = Some(switchboard_session_payloads::WaitingReason::Restarted);
    assert_eq!(waiting_prompts, [expected]);
}

/// Each kind of damage, on the middle one of three waiting prompts.
#[derive(Clone, Copy, Debug)]
enum Damage {
    /// Its event's body cannot be decoded.
    Body,
    /// Its place in the index is not a place.
    Place,
    /// Its version is not a version.
    Version,
    /// It names an event that is not a queued prompt.
    WrongEvent,
    /// The event it names is gone.
    MissingEvent,
    /// Its event lies after the newest saved one.
    OutsideTheCut,
    /// It holds the place of the prompt before it.
    OutOfOrder,
    UnknownReason,
}

const BAD: &str = "019f0000-0000-7000-8000-000000000102";
const LAST: &str = "019f0000-0000-7000-8000-000000000103";

async fn damage_middle_row(rig: &Rig, damage: Damage) {
    let sql = match damage {
        Damage::OutOfOrder => return,
        Damage::UnknownReason => {
            "UPDATE session_waiting_prompts SET paused = 1, hold_reason = 'unknown' WHERE request_id = ?"
        }
        Damage::Body => "UPDATE session_events SET body = 'broken' WHERE request_id = ?",
        Damage::Place => "UPDATE session_waiting_prompts SET queue_order = -1 WHERE request_id = ?",
        Damage::Version => {
            "UPDATE session_waiting_prompts SET entry_version = 0 WHERE request_id = ?"
        }
        Damage::WrongEvent => {
            "UPDATE session_waiting_prompts SET queued_event_id = \
             (SELECT event_id FROM session_events WHERE event_number = 1) WHERE request_id = ?"
        }
        Damage::MissingEvent => "DELETE FROM session_events WHERE request_id = ?",
        Damage::OutsideTheCut => {
            "UPDATE session_events SET event_number = 900 WHERE request_id = ?"
        }
    };
    let options = SqliteConnectOptions::new()
        .filename(rig.log_path())
        .foreign_keys(false);
    let mut db = SqliteConnection::connect_with(&options)
        .await
        .expect("existing fixture file");
    let result = sqlx::query(sql)
        .bind(BAD)
        .execute(&mut db)
        .await
        .expect("damage one row");
    assert_eq!(result.rows_affected(), 1);
    db.close().await.expect("close fixture connection");
}

/// Oracle: the owner's rule that one bad record doesn't hide the good ones on display.
#[tokio::test]
async fn every_kind_of_damaged_row_leaves_the_session_and_its_two_neighbours_readable() {
    for damage in [
        Damage::Body,
        Damage::Place,
        Damage::Version,
        Damage::WrongEvent,
        Damage::MissingEvent,
        Damage::OutsideTheCut,
        Damage::OutOfOrder,
        Damage::UnknownReason,
    ] {
        let rig = Rig::open().await;
        let session = rig.add_session("neighbours", None, true).await;
        rig.save(&session, finished("one", 1, "original")).await;
        let bad_order = if matches!(damage, Damage::OutOfOrder) {
            1
        } else {
            2
        };
        for (request, order) in [(QUEUED, 1), (BAD, bad_order), (LAST, 3)] {
            let prompt = queued_prompt_at(order, request, "row", WaitingState::Queued);
            rig.save_command(&session, request, vec![prompt]).await;
        }
        damage_middle_row(&rig, damage).await;

        let connection = rig.connect();
        let reader = owner();
        let response = newest_page(&connection, &reader, &session, 10).await;
        let SessionCallResponse::Ok {
            body: page,
            unreadable_waiting,
            waiting_prompts,
            ..
        } = response
        else {
            panic!("{damage:?} closed the session: {response:?}");
        };

        assert_eq!(unreadable_waiting.map(std::num::NonZeroU32::get), Some(1));
        assert_eq!(page.items, [reply("one", 1, "original")], "{damage:?}");
        let shown: Vec<_> = waiting_prompts
            .iter()
            .map(|entry| {
                (
                    entry.request_id.as_str(),
                    entry.order.get(),
                    entry.preview.text(),
                )
            })
            .collect();
        assert_eq!(shown, [(QUEUED, 1, QUEUED), (LAST, 3, LAST)], "{damage:?}");
        let start = FollowStart::AfterPage {
            history_id: page.history_id.clone(),
            as_of: page.as_of,
        };
        let mut follow = follow_from(&connection, &reader, &session, start, 1 << 20).await;
        let saved = rig.save(&session, finished("two", 2, "live")).await;
        let frame = follow.next_frame().await;
        assert!(
            matches!(&frame, Some(FollowFrame::Event {
                position: SessionPosition::SavedHistory { event, .. },
                ..
            }) if event.get() == saved),
            "{damage:?}: {frame:?}"
        );
    }
}
