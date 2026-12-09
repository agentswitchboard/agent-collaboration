//! R9 on a bounded `post_list` page: the caller's confirmed posts are listed only when they
//! landed after the read inside the positions the page covers; older history and other
//! pages' posts are not repeated, and posts still on their way are always listed.
use std::sync::Arc;

use central_tool_port::{CentralSubmission, PendingPostState, PendingThreadPost};
use hegel::generators as gs;
use serde_json::{Value, json};
use switchboard_workspace_ports::outgoing_write_tools::OwnPendingPosts;
use switchboard_workspace_ports::workspace_list_tools::{
    ChangePosition, ListCursor, ListOrder, PageLimit, PostListArguments,
};

use super::own_posts_tests::{THREAD, WORKSPACE, body, post_item, post_list, thread_scope};
use super::test_fixture::{link_tools, run, workspace_reply};
use crate::FakeCentralToolPort;

fn history_post(number: u64, state: PendingPostState) -> PendingThreadPost {
    PendingThreadPost {
        request_id: format!("019a0000-0000-7000-8003-{number:012x}")
            .parse()
            .unwrap(),
        workspace_id: Some(WORKSPACE.parse().unwrap()),
        thread_id: THREAD.parse().unwrap(),
        flush_at: "2026-11-28T12:01:00Z".parse().unwrap(),
        state,
    }
}

fn history_post_id(number: u64) -> String {
    format!("019a0000-0000-7000-8004-{number:012x}")
}

fn confirmed_at(number: u64) -> PendingPostState {
    PendingPostState::Confirmed {
        post_id: history_post_id(number).parse().unwrap(),
        position: ChangePosition::try_from(number).unwrap(),
    }
}

fn page_answer(items: Vec<Value>, order: &str, next_position: Option<u64>) -> CentralSubmission {
    let next_cursor = next_position.map(|position| json!({"order":order,"position":position}));
    CentralSubmission::Answered(workspace_reply(
        json!({"kind":"done","answer":{"kind":"page",
        "items":items,"nextCursor":next_cursor}}),
    ))
}

fn request_ids(own: Option<OwnPendingPosts>) -> Vec<String> {
    let Some(OwnPendingPosts::Listed { posts }) = own else {
        panic!("expected listed posts, got {own:?}");
    };
    posts
        .into_iter()
        .map(|post| post.request_id.as_str().to_owned())
        .collect()
}

fn ids_of(outbox: &[PendingThreadPost], numbers: &[u64]) -> Vec<String> {
    numbers
        .iter()
        .map(|number| {
            outbox
                .iter()
                .find(|post| {
                    post.request_id
                        .as_str()
                        .ends_with(&format!("{number:012x}"))
                })
                .unwrap()
                .request_id
                .as_str()
                .to_owned()
        })
        .collect()
}

#[test]
fn a_short_newest_first_page_lists_no_confirmed_history_older_than_its_window() {
    // Arrange: 100 posts confirmed at positions 1..=100; the newest-first page of five shows
    // 96..=100 and more remain. One post landed at 105 after the read; two are still on
    // their way.
    let mut outbox: Vec<PendingThreadPost> = (1..=100)
        .map(|number| history_post(number, confirmed_at(number)))
        .collect();
    outbox.push(history_post(105, confirmed_at(105)));
    outbox.push(history_post(
        200,
        PendingPostState::InOutbox {
            body: body("Draft"),
        },
    ));
    outbox.push(history_post(
        201,
        PendingPostState::SentAwaitingConfirmation {
            body: body("In flight"),
        },
    ));
    let items = (96..=100)
        .rev()
        .map(|number| post_item(&history_post_id(number), THREAD))
        .collect();
    let port = Arc::new(
        FakeCentralToolPort::answering([Ok(page_answer(items, "newestFirst", Some(96)))])
            .with_pending_posts([Ok(outbox.clone())]),
    );
    let arguments = PostListArguments {
        cursor: ListCursor::start(ListOrder::NewestFirst),
        limit: PageLimit::try_from(5).unwrap(),
        ..post_list(thread_scope())
    };

    // Act
    let output = run(link_tools(port).list_posts(arguments));

    // Assert
    assert_eq!(
        request_ids(output.own_pending_posts),
        ids_of(&outbox, &[105, 200, 201]),
        "only the post confirmed after the read and the two on their way are listed"
    );
}

#[test]
fn a_continued_oldest_first_page_lists_only_confirmed_posts_missing_inside_its_window() {
    // Arrange: the page continues after position 10, shows 12 and 15, and more remain, so
    // Central's next cursor is its last shown item, 15. Posts confirmed at 5 and 20 lie
    // outside (10, 15]; 13 lies inside but is missing, so it landed after the read.
    let outbox: Vec<PendingThreadPost> = [5, 12, 13, 15, 20]
        .into_iter()
        .map(|number| history_post(number, confirmed_at(number)))
        .collect();
    let items = [12, 15]
        .into_iter()
        .map(|number| post_item(&history_post_id(number), THREAD))
        .collect();
    let port = Arc::new(
        FakeCentralToolPort::answering([Ok(page_answer(items, "oldestFirst", Some(15)))])
            .with_pending_posts([Ok(outbox.clone())]),
    );
    let arguments = PostListArguments {
        cursor: ListCursor::start(ListOrder::OldestFirst)
            .continue_past(ChangePosition::try_from(10).unwrap()),
        limit: PageLimit::try_from(2).unwrap(),
        ..post_list(thread_scope())
    };

    // Act
    let output = run(link_tools(port).list_posts(arguments));

    // Assert
    assert_eq!(
        request_ids(output.own_pending_posts),
        ids_of(&outbox, &[13])
    );
}

/// Central's posts at the time of the read occupy positions up to this one; every post
/// confirmed after the read lands above it.
const READ_AT: u64 = 20;

/// Central's page for a cursor, as `workspace-rules` pages it: positions strictly past the
/// cursor in its direction, `limit` of them, and a next cursor at the last shown item only
/// when more remain.
fn central_page(
    order: ListOrder,
    after: Option<u64>,
    limit: usize,
    existing: &[u64],
) -> (Vec<u64>, Option<u64>) {
    let mut eligible: Vec<u64> = existing
        .iter()
        .copied()
        .filter(|position| match (order, after) {
            (_, None) => true,
            (ListOrder::OldestFirst, Some(after)) => *position > after,
            (ListOrder::NewestFirst, Some(before)) => *position < before,
        })
        .collect();
    if order == ListOrder::NewestFirst {
        eligible.reverse();
    }
    let more = eligible.len() > limit;
    eligible.truncate(limit);
    let next = more.then(|| *eligible.last().unwrap());
    (eligible, next)
}

/// How many generated posts reached each listing outcome across the whole campaign.
#[derive(Debug, Default)]
struct WindowReach {
    history_dropped: usize,
    shown_dropped: usize,
    late_kept: usize,
    late_dropped: usize,
    pending_kept: usize,
    oldest_first_pages: usize,
    newest_first_pages: usize,
    bounded_pages: usize,
    last_pages: usize,
}

#[test]
fn bounded_pages_in_both_directions_list_only_posts_that_landed_inside_them_after_the_read() {
    // Act
    let mut reached = WindowReach::default();
    hegel::Hegel::new(|case: hegel::TestCase| page_history(&case, &mut reached))
        .settings(hegel::Settings::new().test_cases(150))
        .run();

    // Assert: every listing outcome was reached in both directions, bounded and last pages.
    for count in [
        reached.history_dropped,
        reached.shown_dropped,
        reached.late_kept,
        reached.late_dropped,
        reached.pending_kept,
        reached.oldest_first_pages,
        reached.newest_first_pages,
        reached.bounded_pages,
        reached.last_pages,
    ] {
        assert!(count > 0, "{reached:?}");
    }
}

fn page_history(case: &hegel::TestCase, reached: &mut WindowReach) {
    // Arrange: Central's posts at the read, which of them are the caller's, posts the caller
    // had confirmed after the read, and posts still on their way.
    let existing: Vec<u64> = (1..=READ_AT)
        .filter(|_| case.draw(gs::booleans()))
        .collect();
    let late: Vec<u64> = (READ_AT + 1..=READ_AT + 3)
        .filter(|_| case.draw(gs::booleans()))
        .collect();
    let order = if case.draw(gs::booleans()) {
        ListOrder::OldestFirst
    } else {
        ListOrder::NewestFirst
    };
    let after = case
        .draw(gs::booleans())
        .then(|| case.draw(gs::integers::<u64>().min_value(0).max_value(READ_AT)));
    let limit = case.draw(gs::integers::<usize>().min_value(1).max_value(6));
    let (shown, next) = central_page(order, after, limit, &existing);
    let mut outbox: Vec<PendingThreadPost> = existing
        .iter()
        .copied()
        .filter(|_| case.draw(gs::booleans()))
        .chain(late.iter().copied())
        .map(|number| history_post(number, confirmed_at(number)))
        .collect();
    if case.draw(gs::booleans()) {
        outbox.push(history_post(
            500,
            PendingPostState::InOutbox {
                body: body("Draft"),
            },
        ));
    }
    let (wire_order, cursor) = match order {
        ListOrder::OldestFirst => ("oldestFirst", ListCursor::start(ListOrder::OldestFirst)),
        ListOrder::NewestFirst => ("newestFirst", ListCursor::start(ListOrder::NewestFirst)),
    };
    let cursor = after.map_or(cursor, |after| {
        cursor.continue_past(ChangePosition::try_from(after).unwrap())
    });
    let items = shown
        .iter()
        .map(|number| post_item(&history_post_id(*number), THREAD))
        .collect();
    let port = Arc::new(
        FakeCentralToolPort::answering([Ok(page_answer(items, wire_order, next))])
            .with_pending_posts([Ok(outbox.clone())]),
    );
    let arguments = PostListArguments {
        cursor,
        limit: PageLimit::try_from(u16::try_from(limit).unwrap()).unwrap(),
        ..post_list(thread_scope())
    };

    // Act
    let output = run(link_tools(port).list_posts(arguments));

    // Assert: a post confirmed after the read is newer than every post Central had, so it
    // belongs beside an oldest-first page only when that page is the last one, and beside a
    // newest-first page only when that page starts from the newest end. A post Central had at
    // the read is either on this page or outside it, so it is never listed again.
    let late_belongs_here = match order {
        ListOrder::OldestFirst => next.is_none(),
        ListOrder::NewestFirst => after.is_none(),
    };
    let expected: Vec<String> = outbox
        .iter()
        .filter(|post| match &post.state {
            PendingPostState::Confirmed { position, .. } => {
                late.contains(&position.get()) && late_belongs_here
            }
            _ => true,
        })
        .map(|post| post.request_id.as_str().to_owned())
        .collect();
    assert_eq!(request_ids(output.own_pending_posts), expected);

    for post in &outbox {
        match &post.state {
            PendingPostState::Confirmed { position, .. } => {
                let position = position.get();
                if shown.contains(&position) {
                    reached.shown_dropped += 1;
                } else if !late.contains(&position) {
                    reached.history_dropped += 1;
                } else if late_belongs_here {
                    reached.late_kept += 1;
                } else {
                    reached.late_dropped += 1;
                }
            }
            _ => reached.pending_kept += 1,
        }
    }
    match order {
        ListOrder::OldestFirst => reached.oldest_first_pages += 1,
        ListOrder::NewestFirst => reached.newest_first_pages += 1,
    }
    if next.is_some() {
        reached.bounded_pages += 1;
    } else {
        reached.last_pages += 1;
    }
}
