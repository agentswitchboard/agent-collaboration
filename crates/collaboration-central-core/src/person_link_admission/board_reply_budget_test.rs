//! `fit_page` against the link's real reply frame limit, through the thread
//! list reply, whose summaries carry an unbounded last-post preview.
use super::fit_page;
use central_link_protocol::{
    CorrelationId, LINK_MAX_EGRESS_TEXT_BYTES,
    person_link_rpc::{
        BoardThreadCursor, ListWorkspaceThreadsRpc, PersonBoardThreadPage, PersonBoardThreadState,
        PersonBoardThreadSummary,
    },
};
use central_storage::StoreFailure;
use fleet_identity_protocol::OrganizationId;
use workspace_ids::ThreadId;

fn parse<Value: serde::de::DeserializeOwned>(text: &str) -> Value {
    serde_json::from_value(serde_json::Value::String(text.to_owned())).unwrap()
}

fn thread_id(serial: u64) -> ThreadId {
    parse(&format!("01890f2e-7b4c-7cc0-98c4-{serial:012x}"))
}

/// A thread whose last-post preview is `preview_bytes` long.
fn summary(serial: u64, preview_bytes: usize) -> PersonBoardThreadSummary {
    PersonBoardThreadSummary {
        workspace_id: parse("01890f2e-7b4c-7cc0-98c4-0000000000e1"),
        thread_id: thread_id(serial),
        title: parse("T"),
        state: PersonBoardThreadState::Active,
        post_count: 1,
        last_activity_at_ms: 7,
        last_post_at_ms: Some(0),
        last_post_preview: Some("a".repeat(preview_bytes)),
        seated_actors: Vec::new(),
    }
}

/// The production thread-page builder: `next` names the last kept thread
/// when more follow.
fn fit(
    threads: Vec<PersonBoardThreadSummary>,
    more_fetched: bool,
) -> Result<PersonBoardThreadPage, StoreFailure> {
    let correlation: CorrelationId = parse("01890f2e-7b4c-7cc0-98c4-0000000000c1");
    let target: OrganizationId = parse("01890f2e-7b4c-7cc0-98c4-0000000000f7");
    fit_page::<ListWorkspaceThreadsRpc, _>(
        &correlation,
        &target,
        threads,
        more_fetched,
        |threads, more| PersonBoardThreadPage {
            next: more
                .then(|| {
                    threads.last().map(|thread| BoardThreadCursor {
                        thread_id: thread.thread_id.clone(),
                        last_activity_at_ms: thread.last_activity_at_ms,
                    })
                })
                .flatten(),
            threads,
        },
    )
}

fn kept_ids(page: &PersonBoardThreadPage) -> Vec<ThreadId> {
    page.threads
        .iter()
        .map(|thread| thread.thread_id.clone())
        .collect()
}

#[test]
fn no_stored_items_make_an_empty_page_that_ends_the_walk() {
    // Act
    let page = fit(Vec::new(), false).unwrap();

    // Assert
    assert_eq!(
        page,
        PersonBoardThreadPage {
            threads: Vec::new(),
            next: None,
        }
    );
}

#[test]
fn a_page_over_the_frame_limit_keeps_the_longest_prefix_and_continues_after_it() {
    // Arrange: five 300,000-byte threads; three fit one 1 MiB frame, four do not.
    let threads = (1..=5).map(|serial| summary(serial, 300_000)).collect();

    // Act
    let page = fit(threads, false).unwrap();

    // Assert
    assert_eq!(
        kept_ids(&page),
        vec![thread_id(1), thread_id(2), thread_id(3)]
    );
    assert_eq!(
        page.next,
        Some(BoardThreadCursor {
            thread_id: thread_id(3),
            last_activity_at_ms: 7
        })
    );
}

#[test]
fn a_first_item_inside_the_real_limit_but_past_the_extras_reserve_is_still_sent() {
    // Arrange: 1,000,000 bytes fit a 1 MiB frame, though not beside the 64 KiB reserve.
    let threads = vec![summary(1, 1_000_000), summary(2, 1_000_000)];

    // Act
    let page = fit(threads, false).unwrap();

    // Assert
    assert_eq!(kept_ids(&page), vec![thread_id(1)]);
    assert_eq!(
        page.next,
        Some(BoardThreadCursor {
            thread_id: thread_id(1),
            last_activity_at_ms: 7
        })
    );
}

#[test]
fn a_single_item_larger_than_the_frame_is_a_central_fault_not_an_empty_page() {
    // Arrange
    let alone = vec![summary(1, LINK_MAX_EGRESS_TEXT_BYTES)];
    let leading = vec![summary(1, LINK_MAX_EGRESS_TEXT_BYTES), summary(2, 10)];

    // Act
    let alone = fit(alone, false);
    let leading = fit(leading, true);

    // Assert
    assert_eq!(alone, Err(StoreFailure::Unavailable));
    assert_eq!(leading, Err(StoreFailure::Unavailable));
}
