//! Force the interval where admission has succeeded but the reader has no position yet.
use switchboard_session_calls::{
    AuthorizedSessionEnding, InspectRequest, InspectResponse, PageBody, PageRequest, PageResponse,
    PageSelector, ReadContractVersion, SearchHitRef, SessionCallResponse, SessionReadEnding,
    SessionReadiness, SessionTargetError, StartAgainReason, WaitingPromptState,
};
use switchboard_session_log::{CommandEvent, SessionLogEventPayload, WaitingState};
use switchboard_session_ports::SessionReadPort;
use switchboard_session_read_service::{ReadConnection, ReadLimits};

use crate::support::{Rig, TestSession, body_of, finished, limit, newest_page, owner};
use crate::v22_pinned_queue::{first_entry, pinned_reads};
use crate::v29_receipts_to_readers::{QUEUED, queued_prompt, queued_prompt_at};

async fn open_queue(rig: &Rig) -> TestSession {
    let session = rig.add_session("capture", None, true).await;
    for place in 1..=3 {
        rig.save(
            &session,
            finished(&format!("item-{place}"), place, "answer"),
        )
        .await;
    }
    assert_eq!(
        rig.save_command(&session, QUEUED, vec![queued_prompt()])
            .await,
        4
    );
    session
}

fn page(session: &TestSession, selector: PageSelector, bytes: u32) -> PageRequest {
    PageRequest {
        side_lease_id: None,
        address: session.address.clone(),
        selector,
        read_version: ReadContractVersion::SERVED,
        limit: limit(3),
        max_bytes: limit(bytes),
    }
}

async fn fresh_reads(
    connection: &ReadConnection,
    session: &TestSession,
    hit: &PageBody,
) -> (PageResponse, PageResponse, InspectResponse) {
    let reader = owner();
    let around = PageSelector::Around {
        target: SearchHitRef {
            history_id: hit.history_id.clone(),
            item_id: "item-2".parse().expect("item"),
            place: 2.into(),
            revision: 2.into(),
        },
    };
    let inspect = InspectRequest {
        side_lease_id: None,
        address: session.address.clone(),
        read_version: ReadContractVersion::SERVED,
    };
    tokio::join!(
        newest_page(connection, &reader, session, 3),
        connection.page(&reader, page(session, around, 512 * 1024)),
        connection.inspect(&reader, inspect),
    )
}

fn assert_endings(
    (newest, around, inspect): (PageResponse, PageResponse, InspectResponse),
    ending: AuthorizedSessionEnding,
) {
    let ending = SessionReadEnding::Authorized { ending };
    for response in [newest, around] {
        assert_eq!(
            response,
            SessionCallResponse::Ending {
                ending: ending.clone()
            }
        );
    }
    assert_eq!(inspect, SessionCallResponse::Ending { ending });
}

#[tokio::test]
async fn a_claim_after_admission_changes_both_the_answer_and_the_pin() {
    let rig = Rig::open().await;
    let session = open_queue(&rig).await;
    let connection = rig.connect();
    let reader = owner();
    let hit = body_of(newest_page(&connection, &reader, &session, 3).await);
    assert_eq!(hit.as_of.get(), 4);
    let hold = rig.gate.capture_hold().hold().await;
    let ((newest, around, inspect), ()) =
        tokio::join!(fresh_reads(&connection, &session, &hit), async {
            rig.gate.capture_hold().until_waiting(3).await;
            let command = CommandEvent::Claimed {
                turn_id: None,
                admission_id: "claim".into(),
            };
            assert_eq!(
                rig.save_command(
                    &session,
                    QUEUED,
                    vec![SessionLogEventPayload::Command { command }]
                )
                .await,
                5
            );
            drop(hold);
        });
    for response in [newest, around] {
        let SessionCallResponse::Ok {
            body,
            waiting_prompts,
            ..
        } = response
        else {
            panic!("page refused")
        };
        assert_eq!(body.history_id, hit.history_id);
        assert_eq!(body.as_of.get(), 5);
        assert!(waiting_prompts.is_empty());
        let (older, newer, waits) = pinned_reads(&connection, &reader, &session, &body).await;
        for page in [older, newer] {
            assert!(
                matches!(page, SessionCallResponse::Ok { body, waiting_prompts, .. } if body.as_of.get() == 5 && waiting_prompts.is_empty())
            );
        }
        assert!(
            matches!(waits, SessionCallResponse::Ok { body, waiting_prompts, .. } if body.as_of.get() == 5 && waiting_prompts.is_empty())
        );
    }
    let SessionCallResponse::Ok {
        body,
        waiting_prompts,
        ..
    } = inspect
    else {
        panic!("inspect refused")
    };
    assert!(waiting_prompts.is_empty());
    assert_eq!(
        body.readiness,
        SessionReadiness::Live {
            history_id: hit.history_id,
            saved_head: 5.into(),
            router_run_id: rig.run_id()
        }
    );
}

#[tokio::test]
async fn replacement_after_admission_ends_all_three_reads_without_keeping_a_pin() {
    let rig = Rig::open_with(ReadLimits {
        pins_per_connection: 1,
        ..ReadLimits::default()
    })
    .await;
    let session = open_queue(&rig).await;
    let hit = body_of(newest_page(&rig.connect(), &owner(), &session, 3).await);
    let connection = rig.connect();
    let hold = rig.gate.capture_hold().hold().await;
    let (responses, history) = tokio::join!(fresh_reads(&connection, &session, &hit), async {
        rig.gate.capture_hold().until_waiting(3).await;
        let history = rig
            .writer
            .replace_history(&session.key, false)
            .await
            .expect("replacement");
        drop(hold);
        history
    });
    assert_endings(
        responses,
        AuthorizedSessionEnding::StartAgain {
            address: session.address.clone(),
            reason: StartAgainReason::HistoryReplaced,
        },
    );
    let fresh = body_of(newest_page(&connection, &owner(), &session, 1).await);
    assert_eq!(fresh.history_id.as_str(), history.as_str());
    assert_eq!(fresh.as_of.get(), 0);
}

#[tokio::test]
async fn a_row_out_of_order_is_left_out_of_fresh_reads_and_never_changes_a_held_position() {
    let rig = Rig::open().await;
    let session = open_queue(&rig).await;
    let connection = rig.connect();
    let reader = owner();
    let pin = body_of(newest_page(&connection, &reader, &session, 3).await);
    // The log accepts raw command events. Bypass admission to give two rows the same FIFO order.
    let duplicate = "019f0000-0000-7000-8000-000000000102";
    rig.save_command(&session, duplicate, vec![queued_prompt()])
        .await;
    let expected = [first_entry(1, WaitingPromptState::Queued)];
    let (older, newer, waits) = pinned_reads(&connection, &reader, &session, &pin).await;
    for page in [older, newer] {
        assert!(
            matches!(page, SessionCallResponse::Ok { waiting_prompts, body, .. } if waiting_prompts == expected && body.as_of == pin.as_of)
        );
    }
    assert!(
        matches!(waits, SessionCallResponse::Ok { waiting_prompts, body, .. } if waiting_prompts == expected && body.as_of == pin.as_of)
    );
    let (newest, around, inspect) = fresh_reads(&connection, &session, &pin).await;
    for page in [newest, around] {
        assert!(
            matches!(&page, SessionCallResponse::Ok { waiting_prompts, body, .. }
                if *waiting_prompts == expected && body.as_of.get() == pin.as_of.get() + 1),
            "{page:?}"
        );
    }
    assert!(
        matches!(&inspect, SessionCallResponse::Ok { waiting_prompts, .. }
            if *waiting_prompts == expected),
        "{inspect:?}"
    );
}

#[tokio::test]
async fn both_page_directions_budget_all_thirty_two_summaries() {
    let rig = Rig::open().await;
    let session = open_queue(&rig).await;
    let connection = rig.connect();
    let reader = owner();
    for order in 2..=32 {
        let id = format!("019f0000-0000-7000-8000-{order:012x}");
        let payload = queued_prompt_at(
            order,
            &"x".repeat(256),
            &"y".repeat(256),
            WaitingState::Queued,
        );
        rig.save_command(&session, &id, vec![payload]).await;
    }
    let pin = body_of(newest_page(&connection, &reader, &session, 3).await);
    for selector in [
        PageSelector::OlderThan {
            pin_id: pin.pin_id.clone(),
            before: 2.into(),
        },
        PageSelector::NewerThan {
            pin_id: pin.pin_id.clone(),
            after: 2.into(),
        },
    ] {
        let full = connection
            .page(&reader, page(&session, selector.clone(), 512 * 1024))
            .await;
        assert!(
            matches!(&full, SessionCallResponse::Ok { waiting_prompts, body, .. } if waiting_prompts.len() == 32 && body.items.len() == 1)
        );
        let needed =
            u32::try_from(serde_json::to_vec(&full).expect("encoded").len()).expect("bytes");
        assert_eq!(
            connection
                .page(&reader, page(&session, selector.clone(), needed))
                .await,
            full
        );
        assert_eq!(
            connection
                .page(&reader, page(&session, selector, needed - 1))
                .await,
            SessionCallResponse::TargetError {
                address: session.address.clone(),
                error: SessionTargetError::ItemTooLarge {
                    needed_bytes: limit(needed)
                }
            }
        );
    }
}
