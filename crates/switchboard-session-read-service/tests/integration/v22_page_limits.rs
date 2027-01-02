//! R52, R53, R72. Measure the page a reader receives, including its envelope.
use switchboard_session_calls::{
    PageBody, PageEdge, PageRequest, PageResponse, PageSelector, ReadContractVersion, SearchHitRef,
    SessionCallResponse, SessionReadEnding, SessionTargetError, WaitingPromptState,
};
use switchboard_session_log::{
    CommandEvent, QueuePauseReason, SessionLogEventPayload, WaitingState,
};
use switchboard_session_ports::SessionReadPort;
use switchboard_session_read_service::{ReadConnection, ReadLimits};

use crate::support::{Rig, TestSession, body_of, finished, limit, newest_page, owner, reply};
use crate::v22_pages_against_live_writer::older_page_reply;
use crate::v22_pinned_queue::first_entry;
use crate::v29_receipts_to_readers::{QUEUED, queued_prompt, queued_prompt_at};

#[tokio::test]
async fn the_sixty_fifth_pin_is_refused_until_a_connection_drops() {
    let rig = Rig::open().await;
    let session = rig.add_session("full", None, true).await;
    let reader = owner();
    let mut holders: Vec<_> = (0..8).map(|_| rig.connect()).collect();
    let ninth = rig.connect();
    rig.save_command(&session, QUEUED, vec![queued_prompt()])
        .await;
    // Give every pin a distinct version, then change the live queue once more.
    let mut pins = Vec::new();
    for connection in &holders {
        for _ in 0..8 {
            let SessionCallResponse::Ok {
                body,
                waiting_prompts,
                ..
            } = newest_page(connection, &reader, &session, 1).await
            else {
                panic!("pin within the limit was refused")
            };
            let version = u32::try_from(pins.len() + 1).expect("version");
            let (state, command) = if version.is_multiple_of(2) {
                (WaitingPromptState::Paused, CommandEvent::QueueResumed)
            } else {
                (
                    WaitingPromptState::Queued,
                    CommandEvent::QueuePaused {
                        waiting_reason: None,
                        reason: QueuePauseReason::UserInterrupt,
                    },
                )
            };
            let expected = [first_entry(version, state)];
            assert_eq!(waiting_prompts, expected);
            assert_eq!(body.as_of.get(), u64::from(version));
            pins.push((connection, body, expected));
            rig.save_command(
                &session,
                QUEUED,
                vec![SessionLogEventPayload::Command { command }],
            )
            .await;
        }
    }
    assert_eq!(
        newest_page(&ninth, &reader, &session, 1).await,
        SessionCallResponse::Ending {
            ending: SessionReadEnding::Refused
        }
    );
    assert_eq!(pins.len(), 64);
    for (connection, pin, expected) in pins {
        let SessionCallResponse::Ok {
            body,
            waiting_prompts,
            ..
        } = older_page_reply(connection, &reader, &session, &pin).await
        else {
            panic!("a held pin must still answer at capacity")
        };
        assert_eq!(body, pin);
        assert_eq!(waiting_prompts, expected);
    }
    drop(holders.pop());
    for _ in 0..8 {
        body_of(newest_page(&ninth, &reader, &session, 1).await);
    }
}

async fn page(
    connection: &ReadConnection,
    session: &TestSession,
    selector: PageSelector,
    bytes: u32,
) -> PageResponse {
    connection
        .page(
            &owner(),
            PageRequest {
                side_lease_id: None,
                address: session.address.clone(),
                selector,
                limit: limit(5000),
                max_bytes: limit(bytes),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await
}

fn around(body: &PageBody, place: u64) -> PageSelector {
    PageSelector::Around {
        target: SearchHitRef {
            history_id: body.history_id.clone(),
            item_id: format!("item-{place}").parse().expect("item"),
            place: place.into(),
            revision: place.into(),
        },
    }
}

async fn wide_page(
    connection: &ReadConnection,
    session: &TestSession,
    selector: PageSelector,
) -> PageBody {
    let response = page(connection, session, selector, 1_000_000_000).await;
    let bytes = serde_json::to_vec(&response).expect("encoded").len();
    assert!(bytes <= 512 * 1024, "received {bytes} bytes");
    let body = body_of(response);
    assert!(
        (1..=64).contains(&body.items.len()),
        "{} items",
        body.items.len()
    );
    body
}

async fn walk_pages(count: u64, width: usize, capacity: usize) {
    let rig = Rig::open().await;
    let session = rig.add_session("walk", None, true).await;
    let connection = rig.connect();
    let text = "x".repeat(width);
    let expected: Vec<_> = (1..=count)
        .map(|n| reply(&format!("item-{n}"), n, &text))
        .collect();
    let events = (1..=count)
        .map(|n| {
            rig.writer
                .new_event(finished(&format!("item-{n}"), n, &text))
        })
        .collect();
    rig.writer
        .commit_events(session.key.clone(), None, events)
        .await
        .expect("seed");

    let newest = wide_page(&connection, &session, PageSelector::Newest).await;
    assert_eq!(newest.items.len(), capacity);
    assert_eq!(newest.newer, PageEdge::Exhausted);
    let center = wide_page(&connection, &session, around(&newest, count / 2)).await;
    assert_eq!(center.items.len(), capacity);
    assert!(
        center
            .items
            .iter()
            .any(|item| item.order.get() == count / 2)
    );
    assert!(
        matches!(center.older, PageEdge::More { .. })
            && matches!(center.newer, PageEdge::More { .. })
    );
    for start in [newest, center] {
        let mut seen = start.items;
        let mut older = start.older;
        let mut newer = start.newer;
        while let PageEdge::More { from } = older {
            assert_eq!(seen.first().expect("oldest").order, from);
            let next = wide_page(
                &connection,
                &session,
                PageSelector::OlderThan {
                    pin_id: start.pin_id.clone(),
                    before: from,
                },
            )
            .await;
            assert_eq!(next.pin_id, start.pin_id);
            older = next.older;
            seen.splice(0..0, next.items);
            assert!(seen.len() <= expected.len());
        }
        while let PageEdge::More { from } = newer {
            assert_eq!(seen.last().expect("newest").order, from);
            let next = wide_page(
                &connection,
                &session,
                PageSelector::NewerThan {
                    pin_id: start.pin_id.clone(),
                    after: from,
                },
            )
            .await;
            assert_eq!(next.pin_id, start.pin_id);
            newer = next.newer;
            seen.extend(next.items);
            assert!(seen.len() <= expected.len());
        }
        assert_eq!(seen, expected);
    }
    let small = body_of(newest_page(&connection, &owner(), &session, 3).await);
    assert_eq!(small.items, expected[expected.len() - 3..]);
}

#[tokio::test]
async fn item_ceiling_preserves_every_item_across_both_cursors() {
    walk_pages(193, 12, 64).await;
}

#[tokio::test]
async fn byte_ceiling_preserves_whole_large_items_across_both_cursors() {
    walk_pages(20, 100 * 1024, 5).await;
}

#[tokio::test]
async fn waiting_prompts_count_toward_the_exact_bytes_needed_by_the_first_item() {
    let rig = Rig::open().await;
    let session = rig.add_session("queued", None, true).await;
    rig.save(&session, finished("item-1", 1, "answer")).await;
    rig.save_command(&session, QUEUED, vec![queued_prompt()])
        .await;
    let connection = rig.connect();
    let first = wide_page(&connection, &session, PageSelector::Newest).await;
    for selector in [PageSelector::Newest, around(&first, 1)] {
        let full = page(&connection, &session, selector.clone(), 512 * 1024).await;
        assert!(
            matches!(&full,SessionCallResponse::Ok {waiting_prompts,..} if waiting_prompts.len()==1)
        );
        let needed =
            u32::try_from(serde_json::to_vec(&full).expect("encoded").len()).expect("size");
        let short = page(&connection, &session, selector.clone(), needed - 1).await;
        assert_eq!(
            short,
            SessionCallResponse::TargetError {
                address: session.address.clone(),
                error: SessionTargetError::ItemTooLarge {
                    needed_bytes: limit(needed)
                }
            }
        );
        let exact = page(&connection, &session, selector, needed).await;
        assert_eq!(
            serde_json::to_vec(&exact).expect("encoded").len(),
            needed as usize
        );
        assert_eq!(body_of(exact).items, first.items);
    }
}

#[tokio::test]
async fn even_an_empty_page_must_fit_its_waiting_list_and_envelope() {
    let rig = Rig::open().await;
    let session = rig.add_session("empty", None, true).await;
    rig.save_command(&session, QUEUED, vec![queued_prompt()])
        .await;
    let connection = rig.connect();
    let full = page(&connection, &session, PageSelector::Newest, 512 * 1024).await;
    let needed = u32::try_from(serde_json::to_vec(&full).expect("encoded").len()).expect("size");
    let short = page(&connection, &session, PageSelector::Newest, needed - 1).await;
    assert_eq!(
        short,
        SessionCallResponse::TargetError {
            address: session.address.clone(),
            error: SessionTargetError::ItemTooLarge {
                needed_bytes: limit(needed)
            },
        }
    );
    let exact = page(&connection, &session, PageSelector::Newest, needed).await;
    assert_eq!(
        serde_json::to_vec(&exact).expect("encoded").len(),
        needed as usize
    );
    assert!(
        matches!(&exact,SessionCallResponse::Ok{waiting_prompts,..} if waiting_prompts.len()==1)
    );
    let body = body_of(exact);
    assert!(body.items.is_empty());
    assert_eq!(
        (body.older, body.newer),
        (PageEdge::Exhausted, PageEdge::Exhausted)
    );
}

#[tokio::test]
async fn server_byte_cap_includes_the_queued_prompt_when_the_caller_allows_more() {
    let rig = Rig::open_with(ReadLimits {
        page_byte_cap: limit(800),
        ..ReadLimits::default()
    })
    .await;
    let session = rig.add_session("queued", None, true).await;
    rig.save(&session, finished("item-1", 1, "first")).await;
    rig.save(&session, finished("item-2", 2, "second")).await;
    let connection = rig.connect();
    let before = wide_page(&connection, &session, PageSelector::Newest).await;
    assert_eq!(before.items.len(), 2);
    rig.save_command(&session, QUEUED, vec![queued_prompt()])
        .await;
    for selector in [PageSelector::Newest, around(&before, 2)] {
        let response = page(&connection, &session, selector, 1_000_000_000).await;
        assert!(serde_json::to_vec(&response).expect("encoded").len() <= 800);
        assert!(
            matches!(&response,SessionCallResponse::Ok{waiting_prompts,..} if waiting_prompts.len()==1)
        );
        let body = body_of(response);
        assert_eq!(body.items, [reply("item-2", 2, "second")]);
        assert_eq!(body.older, PageEdge::More { from: 2.into() });
    }
}

#[tokio::test]
async fn oversized_waiting_aliases_leave_newest_and_around_pages_readable() {
    let rig = Rig::open().await;
    let session = rig.add_session("aliases", None, true).await;
    rig.save(&session, finished("item-1", 1, "answer")).await;
    let connection = rig.connect();
    let before = wide_page(&connection, &session, PageSelector::Newest).await;
    let aliases = ["x".repeat(600 * 1024), format!("a{}", "é".repeat(200))];
    for (id, order, alias, state) in [
        (QUEUED, 1, &aliases[0], WaitingState::Queued),
        (
            "019f0000-0000-7000-8000-000000000102",
            2,
            &aliases[1],
            WaitingState::Paused,
        ),
    ] {
        let payload = queued_prompt_at(order, "run the tests next", alias, state);
        rig.save_command(&session, id, vec![payload]).await;
    }

    let expected = ["x".repeat(256), format!("a{}", "é".repeat(127))];
    for selector in [PageSelector::Newest, around(&before, 1)] {
        let response = page(&connection, &session, selector, 512 * 1024).await;
        assert!(serde_json::to_vec(&response).expect("encoded").len() <= 512 * 1024);
        let SessionCallResponse::Ok {
            body,
            waiting_prompts,
            ..
        } = response
        else {
            panic!("the waiting list locked out the page: {response:?}");
        };
        assert_eq!(body.items, [reply("item-1", 1, "answer")]);
        assert_eq!(waiting_prompts.len(), 2);
        for (entry, prefix) in waiting_prompts.iter().zip(&expected) {
            let alias = entry.display_alias.as_deref().expect("alias");
            assert!(alias.len() <= 256);
            assert_eq!(alias, prefix);
        }
    }
    let stored = rig
        .writer
        .waiting_prompts(&session.key)
        .await
        .expect("saved prompts")
        .entries;
    assert_eq!(stored.len(), 2);
    for (entry, original) in stored.iter().zip(&aliases) {
        assert_eq!(entry.prompt.display_alias.as_ref(), Some(original));
    }
}
