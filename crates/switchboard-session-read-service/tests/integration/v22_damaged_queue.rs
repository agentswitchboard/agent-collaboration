//! A damaged queue makes one session unsafe to display, even after startup repair.
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_session_calls::{
    AuthorizedSessionEnding, FollowFrame, FollowStart, ReadContractVersion, SearchRequest,
    SearchResponse, SearchSelector, SessionCallResponse, SessionPosition, SessionReadEnding,
    UnavailableReason, WaitingPromptState,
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

async fn expect_unavailable(rig: &Rig, session: &TestSession) {
    assert_eq!(
        newest_page(&rig.connect(), &owner(), session, 10).await,
        SessionCallResponse::Ending {
            ending: SessionReadEnding::Authorized {
                ending: AuthorizedSessionEnding::Unavailable {
                    address: session.address.clone(),
                    reason: UnavailableReason::StoreUnavailable,
                },
            },
        },
    );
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
                machine_id: rig.machine_id(),
                selector: SearchSelector::Words {
                    words: "heron".parse().expect("words"),
                },
                limit: limit(10),
                read_version: ReadContractVersion::FIRST,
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
async fn one_damaged_waiting_row_refuses_only_its_own_session() {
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
    expect_unavailable(&rig, &first).await;
    let rig = rig.restart(true).await;
    expect_unavailable(&rig, &first).await;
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
    assert_eq!(
        waiting_prompts,
        [first_entry(2, WaitingPromptState::Paused)]
    );
}
