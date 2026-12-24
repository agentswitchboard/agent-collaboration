//! `session-stream/DEL-15` R75 end to end: the command owner over the Host's real Central port
//! (`HostSessionCommandAdapter` over the supervisor's title producer), a real session log on a
//! SQLite file, and a real Tokio Central. A rename whose title Central never settled stays owed
//! in the log across a Router restart, and once Central is back the owner's retry delivers
//! exactly that title and stops owing it.
//!
//! Waits are bounded by attempts, never by wall-clock time.

use std::sync::Arc;

use collaboration_protocol::ProviderIdentity;
use switchboard_session_calls::CommandEnding;
use switchboard_session_events::{session_log_input, session_log_key};

use super::router_title_central_fixture::{TitleCentral, stored, untitled};
use super::router_title_run_fixture::{OneSession, RouterRun, owed};

const TITLE: &str = "Release notes for 0.2";
const FIRST_RUN: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0d02";
const RESTARTED_RUN: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0d03";
const RENAME_REQUEST: &str = "01a22cde-9655-7901-9dfd-3bd58f3b0d06";

/// Oracle: R75, M21 — the command owner marks a title published only when Central settled
/// it. With Central's link down the rename is answered `Renamed` but its title stays owed;
/// the Router stops (the producer and its lane end) and restarts on the same log, which still
/// owes the title; Central still has none when its link is back; the restarted owner's retry
/// delivers exactly that title, and the log stops owing it.
#[tokio::test]
async fn a_rename_central_never_settled_stays_owed_across_a_restart_until_central_stores_it() {
    // Arrange: a session registered with Central, its log, and the first Router run.
    let mut fixture = TitleCentral::start(
        "router-title-durable",
        "019f0000-0000-7000-8000-00000000d153",
    )
    .await;
    let store = fixture.open_store().await;
    let (target, central_id) = fixture.register_session(&store, "router-renamed").await;
    let board = ProviderIdentity::session_to_board(&target).unwrap();
    let key = session_log_key(&board);
    let log_path = fixture.root().join("session-log.sqlite");
    let directory = Arc::new(OneSession::listing(&key));
    let first = RouterRun::start(&fixture, &store, &log_path, &directory, FIRST_RUN).await;
    first
        .writer
        .ensure_session(&session_log_input(&board))
        .await
        .unwrap();

    // Act 1: Central's link is down while the owner renames the session.
    fixture.take_link_down().await;
    let renamed = first.rename(&fixture, RENAME_REQUEST, TITLE).await;
    let owed_before_restart = owed(&first.writer, &key).await;
    let central_before_restart = fixture.stored_title(&central_id).await;

    // Act 2: the Router stops and starts again on the same log; Central comes back.
    first.stop().await;
    let restarted = RouterRun::start(&fixture, &store, &log_path, &directory, RESTARTED_RUN).await;
    let owed_after_restart = owed(&restarted.writer, &key).await;
    fixture.bring_link_up().await;
    let central_before_retry = fixture.stored_title(&central_id).await;
    restarted.service.publish_pending_titles().await;
    let central_after_retry = fixture.stored_title(&central_id).await;
    let owed_after_retry = owed(&restarted.writer, &key).await;
    restarted.stop().await;

    // Assert
    assert!(
        matches!(&renamed, CommandEnding::Renamed { title, .. } if title == TITLE),
        "{renamed:?}"
    );
    assert_eq!(
        owed_before_restart,
        vec![TITLE.to_owned()],
        "the unsettled title stays owed"
    );
    assert_eq!(central_before_restart, untitled());
    assert_eq!(
        owed_after_restart,
        vec![TITLE.to_owned()],
        "the owed title survives the restart"
    );
    assert_eq!(
        central_before_retry,
        untitled(),
        "nothing in memory survived to deliver it"
    );
    assert_eq!(central_after_retry, stored(TITLE, 1));
    assert!(owed_after_retry.is_empty(), "{owed_after_retry:?}");

    fixture.close().await;
}
