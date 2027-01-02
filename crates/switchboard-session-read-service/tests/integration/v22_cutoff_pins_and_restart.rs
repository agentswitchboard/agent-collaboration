//! V22 (R39, R52, A16, A17, R38): a slow reader is cut off while the writer and a second
//! reader carry on; pins keep their fixed expiry and caps; a restart honours a saved position
//! and refuses an in-memory one; a replaced history starts readers again, and another session's
//! replaced history reads as unknown; a page never cuts an item, and a failed fresh page holds
//! no pin.

use std::time::Duration;

use switchboard_session_calls::PageResponse;
use switchboard_session_calls::{
    AuthorizedSessionEnding, FollowEnd, FollowFrame, FollowStart, PageRequest, PageSelector,
    ReadContractVersion, SessionCallResponse, SessionPosition, SessionReadEnding,
    SessionTargetError, StartAgainReason,
};
use switchboard_session_payloads::ItemOrder;
use switchboard_session_ports::{FollowFrames, SessionReadPort, VerifiedReadPrincipal};
use switchboard_session_read_service::{ReadConnection, ReadLimits};
use workspace_ids::{HistoryId, PinId, RouterRunId};

use crate::support::{
    RUN, Rig, TestSession, body_of, drain, finished, limit, newest_page, person, ticket_reader,
    workspace,
};
use crate::v22_pages_against_live_writer::{follow_from, older_page, saved_events_through};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_reader_is_cut_off_while_the_writer_and_a_fast_reader_carry_on() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("busy", Some(&a), true).await;
    let connection = rig.connect();
    let page = body_of(newest_page(&connection, &reader, &session, 1).await);
    let after_page = || FollowStart::AfterPage {
        history_id: page.history_id.clone(),
        as_of: page.as_of,
    };
    let mut slow = follow_from(&connection, &reader, &session, after_page(), 2_000).await;
    let mut fast = follow_from(&connection, &reader, &session, after_page(), 1 << 22).await;

    let mut last = 0;
    for index in 1..=40 {
        // The writer never waits for a reader: every save is confirmed.
        last = rig
            .save(
                &session,
                finished(&format!("i{index}"), index, &"x".repeat(200)),
            )
            .await;
    }
    let fast_saw = saved_events_through(&mut fast, last).await;
    assert_eq!(
        fast_saw.len(),
        40,
        "the fast reader is not slowed by the slow one"
    );

    let slow_frames = drain(&mut slow).await;
    let Some(FollowFrame::End {
        end:
            FollowEnd::Ended {
                ending: AuthorizedSessionEnding::CancelledOrTimedOut { .. },
                last_position: Some(SessionPosition::SavedHistory { event, .. }),
            },
        ..
    }) = slow_frames.last()
    else {
        panic!("the slow reader is cut off: {:?}", slow_frames.last());
    };
    let applied = event.get();
    assert!(
        applied < last,
        "cut off before the end ({applied} of {last})"
    );

    let mut resumed = follow_from(
        &rig.connect(),
        &reader,
        &session,
        FollowStart::AfterPosition {
            position: SessionPosition::SavedHistory {
                history_id: page.history_id.clone(),
                event: applied.into(),
            },
        },
        1 << 22,
    )
    .await;
    let rest = saved_events_through(&mut resumed, last).await;
    assert_eq!(rest.first().map(|event| event.0), Some(applied + 1));
    assert_eq!(rest.last().map(|event| event.0), Some(last));
}

async fn older_than(
    connection: &ReadConnection,
    reader: &VerifiedReadPrincipal,
    session: &TestSession,
    pin_id: &PinId,
) -> PageResponse {
    connection
        .page(
            reader,
            PageRequest {
                side_lease_id: None,
                address: session.address.clone(),
                selector: PageSelector::OlderThan {
                    pin_id: pin_id.clone(),
                    before: ItemOrder::from(10),
                },
                limit: limit(5),
                max_bytes: limit(1 << 20),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await
}

fn start_again(session: &TestSession, reason: StartAgainReason) -> PageResponse {
    SessionCallResponse::Ending {
        ending: SessionReadEnding::Authorized {
            ending: AuthorizedSessionEnding::StartAgain {
                address: session.address.clone(),
                reason,
            },
        },
    }
}

#[tokio::test]
async fn a_pin_keeps_its_fixed_five_minute_expiry_and_its_caps() {
    assert_eq!(
        ReadLimits::default().pin_lifetime,
        Duration::from_secs(300),
        "A16: a pin lasts five minutes"
    );
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("pins", Some(&a), true).await;
    rig.save(&session, finished("one", 1, "text")).await;
    let connection = rig.connect();
    let pin = body_of(newest_page(&connection, &reader, &session, 5).await);

    rig.clock
        .advance(Duration::from_secs(290))
        .expect("advance");
    older_page(&connection, &reader, &session, &pin).await;
    rig.clock.advance(Duration::from_secs(11)).expect("advance");
    assert_eq!(
        older_than(&connection, &reader, &session, &pin.pin_id).await,
        start_again(&session, StartAgainReason::PinExpired),
        "using a pin at 290 s does not extend it past 300 s"
    );

    // An expired pin collected when a later pin is taken still reads "start again".
    let collected = body_of(newest_page(&connection, &reader, &session, 5).await);
    rig.clock
        .advance(Duration::from_secs(301))
        .expect("advance");
    body_of(newest_page(&connection, &reader, &session, 5).await);
    assert_eq!(
        older_than(&connection, &reader, &session, &collected.pin_id).await,
        start_again(&session, StartAgainReason::PinExpired),
        "a pin collected after its expiry is answered start again, not refused"
    );

    let full = rig.connect();
    for _ in 0..8 {
        body_of(newest_page(&full, &reader, &session, 1).await);
    }
    assert_eq!(
        newest_page(&full, &reader, &session, 1).await,
        SessionCallResponse::Ending {
            ending: SessionReadEnding::Refused
        },
        "a ninth pin on one connection is refused"
    );
    assert!(matches!(
        newest_page(&rig.connect(), &reader, &session, 1).await,
        SessionCallResponse::Ok { .. }
    ));
}

#[tokio::test]
async fn a_restart_honours_saved_positions_and_starts_in_memory_and_unknown_ones_again() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("restart", Some(&a), true).await;
    rig.save(&session, finished("one", 1, "one")).await;
    rig.save(&session, finished("two", 2, "two")).await;
    // The connection that took the pin stays open across the restart, so only the restart
    // can be what ends the pin.
    let original = rig.connect();
    let page = body_of(newest_page(&original, &reader, &session, 5).await);
    let rig = rig.restart(true).await;
    let connection = rig.connect();

    let mut saved = follow_from(
        &connection,
        &reader,
        &session,
        FollowStart::AfterPosition {
            position: SessionPosition::SavedHistory {
                history_id: page.history_id.clone(),
                event: 1_u64.into(),
            },
        },
        1 << 22,
    )
    .await;
    assert_eq!(
        saved_events_through(&mut saved, 2).await,
        vec![(2, "two".to_owned())],
        "a saved position outlives the restart"
    );

    let old_run: RouterRunId = RUN.parse().expect("run");
    for (start, reason) in [
        (
            FollowStart::AfterPosition {
                position: SessionPosition::InMemoryRun {
                    router_run_id: old_run,
                    event: 1_u64.into(),
                },
            },
            StartAgainReason::RunRestarted,
        ),
        (
            FollowStart::AfterPage {
                history_id: page.history_id.clone(),
                as_of: 99_u64.into(),
            },
            StartAgainReason::PositionUnknown,
        ),
    ] {
        let mut follow = follow_from(&connection, &reader, &session, start, 1 << 22).await;
        assert!(
            matches!(
                follow.next_frame().await,
                Some(FollowFrame::End {
                    end: FollowEnd::Ended {
                        ending: AuthorizedSessionEnding::StartAgain { reason: seen, .. },
                        ..
                    },
                    ..
                }) if seen == reason
            ),
            "{reason:?}"
        );
    }
    assert_eq!(
        older_than(&connection, &reader, &session, &page.pin_id).await,
        start_again(&session, StartAgainReason::PinExpired),
        "pins are memory-only: the old run's pin is answered start again (R52)"
    );
    drop(original);
}

#[tokio::test]
async fn a_history_replaced_at_the_same_number_starts_pages_and_follows_again() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("replaced", Some(&a), true).await;
    rig.save(&session, finished("one", 1, "one")).await;
    let connection = rig.connect();
    let page = body_of(newest_page(&connection, &reader, &session, 5).await);
    let mut live = follow_from(
        &connection,
        &reader,
        &session,
        FollowStart::AfterPage {
            history_id: page.history_id.clone(),
            as_of: page.as_of,
        },
        1 << 22,
    )
    .await;
    rig.writer
        .replace_history(&session.key, false)
        .await
        .expect("replace");
    rig.save(&session, finished("new", 1, "new history")).await;

    let start_again = |reason| {
        move |frame: &Option<FollowFrame>| {
            matches!(frame, Some(FollowFrame::End {
                end: FollowEnd::Ended { ending: AuthorizedSessionEnding::StartAgain { reason: seen, .. }, .. },
                ..
            }) if *seen == reason)
        }
    };
    assert!(start_again(StartAgainReason::HistoryReplaced)(
        &live.next_frame().await
    ));
    let mut late = follow_from(
        &connection,
        &reader,
        &session,
        FollowStart::AfterPage {
            history_id: page.history_id.clone(),
            as_of: page.as_of,
        },
        1 << 22,
    )
    .await;
    assert!(start_again(StartAgainReason::HistoryReplaced)(
        &late.next_frame().await
    ));
    assert!(matches!(
        connection
            .page(
                &reader,
                PageRequest {
                    side_lease_id: None,
                    address: session.address.clone(),
                    selector: PageSelector::OlderThan {
                        pin_id: page.pin_id.clone(),
                        before: ItemOrder::from(10),
                    },
                    limit: limit(5),
                    max_bytes: limit(1 << 20),
                    read_version: ReadContractVersion::SERVED,
                },
            )
            .await,
        SessionCallResponse::Ending {
            ending: SessionReadEnding::Authorized {
                ending: AuthorizedSessionEnding::StartAgain {
                    reason: StartAgainReason::HistoryReplaced,
                    ..
                },
            },
        }
    ));
}

#[tokio::test]
async fn another_sessions_replaced_history_reads_as_unknown_not_replaced() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let followed = rig.add_session("followed", Some(&a), true).await;
    let other = rig.add_session("other", Some(&a), true).await;
    rig.save(&followed, finished("one", 1, "one")).await;
    rig.save(&other, finished("one", 1, "one")).await;
    let connection = rig.connect();
    let other_page = body_of(newest_page(&connection, &reader, &other, 5).await);
    rig.writer
        .replace_history(&other.key, false)
        .await
        .expect("replace the other session's history");
    let followed_page = body_of(newest_page(&connection, &reader, &followed, 5).await);
    rig.writer
        .replace_history(&followed.key, false)
        .await
        .expect("replace the followed session's history");
    let first_end = |history_id: HistoryId| {
        let (connection, reader, followed) = (&connection, &reader, &followed);
        async move {
            follow_from(
                connection,
                reader,
                followed,
                FollowStart::AfterPage {
                    history_id,
                    as_of: 1_u64.into(),
                },
                1 << 22,
            )
            .await
            .next_frame()
            .await
        }
    };

    let never_issued: HistoryId = "01a22cde-9655-7901-9dfd-3bd58f3b9999"
        .parse()
        .expect("history id");
    let unknown = first_end(never_issued).await;
    assert!(
        matches!(
            &unknown,
            Some(FollowFrame::End {
                end: FollowEnd::Ended {
                    ending: AuthorizedSessionEnding::StartAgain {
                        reason: StartAgainReason::PositionUnknown,
                        ..
                    },
                    ..
                },
                ..
            })
        ),
        "{unknown:?}"
    );
    assert_eq!(
        first_end(other_page.history_id).await,
        unknown,
        "another session's replaced history says no more than a history never issued"
    );
    let own = first_end(followed_page.history_id).await;
    assert!(
        matches!(
            &own,
            Some(FollowFrame::End {
                end: FollowEnd::Ended {
                    ending: AuthorizedSessionEnding::StartAgain {
                        reason: StartAgainReason::HistoryReplaced,
                        ..
                    },
                    ..
                },
                ..
            })
        ),
        "the followed session's own replaced history still says so: {own:?}"
    );
}

#[tokio::test]
async fn failed_fresh_pages_hold_no_pin_and_the_negotiated_retry_gets_a_working_one() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("large", Some(&a), true).await;
    rig.save(&session, finished("big", 1, &"y".repeat(4_000)))
        .await;
    let connection = rig.connect();
    let request = |max_bytes| PageRequest {
        side_lease_id: None,
        address: session.address.clone(),
        selector: PageSelector::Newest,
        limit: limit(5),
        max_bytes: limit(max_bytes),
        read_version: ReadContractVersion::SERVED,
    };
    let per_connection = ReadLimits::default().pins_per_connection;

    let mut needed = None;
    for attempt in 1..=per_connection + 3 {
        let reply = connection.page(&reader, request(1_000)).await;
        let SessionCallResponse::TargetError {
            error: SessionTargetError::ItemTooLarge { needed_bytes },
            ..
        } = reply
        else {
            panic!(
                "attempt {attempt} of a page too small for its item still says how much it \
                 needs, not a full pin table: {reply:?}"
            );
        };
        needed = Some(needed_bytes.get());
    }
    let page = body_of(
        connection
            .page(&reader, request(needed.expect("asked at least once")))
            .await,
    );
    assert_eq!(page.items.len(), 1);
    assert!(
        matches!(
            older_than(&connection, &reader, &session, &page.pin_id).await,
            SessionCallResponse::Ok { .. }
        ),
        "the retry's pin is held and works"
    );
    for _ in 1..per_connection {
        body_of(newest_page(&connection, &reader, &session, 1).await);
    }
    assert_eq!(
        newest_page(&connection, &reader, &session, 1).await,
        SessionCallResponse::Ending {
            ending: SessionReadEnding::Refused
        },
        "only delivered pages hold pins: the cap is reached after {per_connection} of them"
    );
}

#[tokio::test]
async fn a_page_never_cuts_an_item_and_names_the_bytes_the_first_one_needs() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("large", Some(&a), true).await;
    rig.save(&session, finished("small", 1, "small")).await;
    rig.save(&session, finished("big", 2, &"y".repeat(4_000)))
        .await;
    let connection = rig.connect();
    let request = |max_bytes| PageRequest {
        side_lease_id: None,
        address: session.address.clone(),
        selector: PageSelector::Newest,
        limit: limit(5),
        max_bytes: limit(max_bytes),
        read_version: ReadContractVersion::SERVED,
    };

    let SessionCallResponse::TargetError {
        error: SessionTargetError::ItemTooLarge { needed_bytes },
        ..
    } = connection.page(&reader, request(1_000)).await
    else {
        panic!("the newest item does not fit 1,000 bytes");
    };
    assert!(needed_bytes.get() > 4_000);
    let fitted = body_of(connection.page(&reader, request(needed_bytes.get())).await);
    assert_eq!(
        fitted.items.len(),
        1,
        "the bytes named fit exactly the first item"
    );
    assert_eq!(fitted.items[0].order.get(), 2);
    assert!(matches!(
        fitted.older,
        switchboard_session_calls::PageEdge::More { from } if from.get() == 2
    ));
}
