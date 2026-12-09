//! R9: a thread read lists the caller's own posts still on their way beside Central's answer,
//! read after Central, never mixed into Central's page, and never twice.
use std::sync::Arc;

use central_tool_port::{
    CentralSubmission, LinkRefusal, MessageFrontRefusal, MessageWriteRefusal, PendingPostState,
    PendingThreadPost, RefusalReason, RequestEndReason,
};
use hegel::generators as gs;
use serde_json::{Value, json};
use switchboard_workspace_ports::outgoing_write_tools::{OwnPendingPosts, PostId, PostText};
use switchboard_workspace_ports::workspace_list_tools::{
    ChangePosition, ListCursor, ListOrder, PageLimit, PostListArguments, PostScope,
};
use switchboard_workspace_ports::workspace_tools::{ThreadId, ThreadShowArguments, WorkspaceId};

use super::test_fixture::{CALLER, admitted_caller, draw_id, link_tools, run, workspace_reply};
use crate::{FakeCentralToolPort, RecordedPendingRead};

const WORKSPACE: &str = "019a0000-0000-7000-8000-000000000081";
const OTHER_WORKSPACE: &str = "019a0000-0000-7000-8000-000000000082";
const THREAD: &str = "019a0000-0000-7000-8000-000000000083";
const OTHER_THREAD: &str = "019a0000-0000-7000-8000-000000000084";
const AREA: &str = "019a0000-0000-7000-8000-000000000085";
const ACTOR: &str = "019a0000-0000-7000-8000-000000000086";
const SHOWN_POST: &str = "019a0000-0000-7000-8000-000000000087";
const UNSHOWN_POST: &str = "019a0000-0000-7000-8000-000000000088";

fn body(text: &str) -> PostText {
    PostText::try_from(text.to_owned()).unwrap()
}

fn pending(
    request: &str,
    workspace: Option<&str>,
    thread: &str,
    state: PendingPostState,
) -> PendingThreadPost {
    PendingThreadPost {
        request_id: format!("019a0000-0000-7000-8001-0000000000{request}")
            .parse()
            .unwrap(),
        workspace_id: workspace.map(|workspace| workspace.parse().unwrap()),
        thread_id: thread.parse().unwrap(),
        flush_at: "2026-11-28T12:01:00Z".parse().unwrap(),
        state,
    }
}

fn confirmed(post: &str) -> PendingPostState {
    PendingPostState::Confirmed {
        post_id: post.parse().unwrap(),
        position: ChangePosition::try_from(7).unwrap(),
    }
}

fn post_item(post: &str, thread: &str) -> Value {
    json!({"kind":"post","item":{"postId":post,"threadId":thread,"author":ACTOR,
        "body":"Already in Central","addressees":[]}})
}

fn page(items: Vec<Value>) -> CentralSubmission {
    CentralSubmission::Answered(workspace_reply(
        json!({"kind":"done","answer":{"kind":"page","items":items,"nextCursor":null}}),
    ))
}

fn post_list(scope: PostScope) -> PostListArguments {
    PostListArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: WORKSPACE.parse().unwrap(),
        scope,
        cursor: ListCursor::start(ListOrder::OldestFirst),
        limit: PageLimit::try_from(20).unwrap(),
    }
}

fn thread_scope() -> PostScope {
    PostScope::Thread {
        thread_id: THREAD.parse().unwrap(),
    }
}

/// The caller's outbox in every state, to this thread, another thread and another workspace.
fn outbox() -> Vec<PendingThreadPost> {
    vec![
        pending(
            "01",
            Some(WORKSPACE),
            THREAD,
            PendingPostState::InOutbox {
                body: body("Draft one"),
            },
        ),
        pending(
            "02",
            Some(WORKSPACE),
            OTHER_THREAD,
            PendingPostState::InOutbox {
                body: body("Other thread"),
            },
        ),
        pending(
            "03",
            Some(OTHER_WORKSPACE),
            THREAD,
            PendingPostState::InOutbox {
                body: body("Other workspace"),
            },
        ),
        pending(
            "04",
            None,
            THREAD,
            PendingPostState::InOutbox {
                body: body("No workspace"),
            },
        ),
        pending("05", Some(WORKSPACE), THREAD, confirmed(SHOWN_POST)),
        pending("06", Some(WORKSPACE), THREAD, confirmed(UNSHOWN_POST)),
        pending(
            "07",
            Some(WORKSPACE),
            THREAD,
            PendingPostState::SentAwaitingConfirmation {
                body: body("Answer lost"),
            },
        ),
        pending(
            "08",
            Some(WORKSPACE),
            THREAD,
            PendingPostState::Refused {
                reason: MessageWriteRefusal::CentralWorkspace(RefusalReason::ThreadResolved {
                    thread_id: THREAD.parse().unwrap(),
                }),
            },
        ),
        pending(
            "09",
            Some(WORKSPACE),
            THREAD,
            PendingPostState::Ended {
                reason: RequestEndReason::NotSentWithin15Minutes,
            },
        ),
    ]
}

fn listed(requests: &[&str]) -> Option<OwnPendingPosts> {
    let outbox = outbox();
    Some(OwnPendingPosts::Listed {
        posts: requests
            .iter()
            .map(|request| {
                outbox
                    .iter()
                    .find(|post| post.request_id.as_str().ends_with(request))
                    .unwrap()
                    .clone()
            })
            .collect(),
    })
}

fn read_after_central() -> Vec<RecordedPendingRead> {
    vec![RecordedPendingRead {
        caller: admitted_caller(),
        after_submissions: 1,
    }]
}

#[test]
fn a_thread_page_lists_the_caller_s_posts_to_that_thread_except_those_on_the_page() {
    // Arrange
    let port = Arc::new(
        FakeCentralToolPort::answering([Ok(page(vec![post_item(SHOWN_POST, THREAD)]))])
            .with_pending_posts([Ok(outbox())]),
    );

    // Act
    let output = run(link_tools(port.clone()).list_posts(post_list(thread_scope())));

    // Assert
    assert_eq!(
        output.own_pending_posts,
        listed(&["01", "06", "07", "08", "09"]),
        "this thread only; the post Central's page shows is not listed again"
    );
    assert!(output.result.succeeded(), "{output:?}");
    assert_eq!(port.pending_reads(), read_after_central());
    assert!(
        output.text.starts_with("Items on this page: 1"),
        "{}",
        output.text
    );
    assert!(
        output
            .text
            .contains("Your posts not yet shown by Central here: 5"),
        "{}",
        output.text
    );
    assert!(output.text.contains("Text: Draft one"), "{}", output.text);
    assert!(!output.text.contains("Other thread"), "{}", output.text);
}

#[test]
fn a_workspace_page_lists_every_thread_of_that_workspace_and_no_other() {
    // Arrange
    let port = Arc::new(
        FakeCentralToolPort::answering([Ok(page(vec![post_item(SHOWN_POST, THREAD)]))])
            .with_pending_posts([Ok(outbox())]),
    );

    // Act
    let output = run(link_tools(port).list_posts(post_list(PostScope::Workspace)));

    // Assert
    assert_eq!(
        output.own_pending_posts,
        listed(&["01", "02", "06", "07", "08", "09"])
    );
}

#[test]
fn an_area_page_lists_no_pending_posts_and_reads_no_outbox() {
    // Arrange
    let port = Arc::new(
        FakeCentralToolPort::answering([Ok(page(vec![]))]).with_pending_posts([Ok(outbox())]),
    );

    // Act
    let output = run(
        link_tools(port.clone()).list_posts(post_list(PostScope::Area {
            area_id: AREA.parse().unwrap(),
        })),
    );

    // Assert
    assert_eq!(output.own_pending_posts, None);
    assert!(port.pending_reads().is_empty(), "the outbox knows no areas");
}

/// Shows the thread to the caller from a Central read that observed the workspace through
/// `observed_through`; the outbox is read after Central, as the tool reads it.
fn show_thread_observed_through(
    observed_through: u64,
) -> (
    switchboard_workspace_ports::link_tool_result::LinkToolOutput,
    Arc<FakeCentralToolPort>,
) {
    let thread = json!({"kind":"done","answer":{"kind":"item","item":{"kind":"thread",
        "item":{"thread":{"threadId":THREAD,"areaId":AREA,"title":"Release","creator":ACTOR,
        "state":"open"},"me":null,"observed_through":observed_through}}}});
    let port = Arc::new(
        FakeCentralToolPort::answering([Ok(CentralSubmission::Answered(workspace_reply(thread)))])
            .with_pending_posts([Ok(outbox())]),
    );
    let input = ThreadShowArguments {
        caller_session_id: CALLER.parse().unwrap(),
        workspace_id: WORKSPACE.parse().unwrap(),
        thread_id: THREAD.parse().unwrap(),
    };
    let output = run(link_tools(port.clone()).show_thread(input));
    (output, port)
}

#[test]
fn a_post_confirmed_after_the_thread_view_was_read_stays_listed_as_confirmed() {
    // Arrange: Central read the thread at position 6; the outbox, read next, already holds
    // posts 05 and 06 confirmed at position 7, which landed between the two reads.
    let observed_before_confirmation = 6;

    // Act
    let (output, port) = show_thread_observed_through(observed_before_confirmation);

    // Assert: the view cannot show them, so they stay listed, confirmed.
    assert_eq!(
        output.own_pending_posts,
        listed(&["01", "05", "06", "07", "08", "09"])
    );
    assert_eq!(port.pending_reads(), read_after_central());
}

#[test]
fn a_thread_view_lists_the_posts_still_on_their_way_but_none_its_read_already_covers() {
    // Arrange: Central read the thread at the confirmations' own position 7.
    let observed_at_confirmation = 7;

    // Act
    let (output, port) = show_thread_observed_through(observed_at_confirmation);

    // Assert
    assert_eq!(output.own_pending_posts, listed(&["01", "07", "08", "09"]));
    assert!(
        output.text.starts_with("Thread: Release"),
        "{}",
        output.text
    );
    assert!(
        output
            .text
            .contains("State: in outbox; it leaves this Mac at 2026-11-28T12:01:00+00:00"),
        "{}",
        output.text
    );
    assert_eq!(port.pending_reads(), read_after_central());
}

#[test]
fn without_a_done_answer_every_covered_post_is_listed_with_the_answer_unchanged() {
    // Arrange
    let port = Arc::new(
        FakeCentralToolPort::answering([Err(LinkRefusal::CentralUnavailable)])
            .with_pending_posts([Ok(outbox())]),
    );

    // Act
    let output = run(link_tools(port).list_posts(post_list(thread_scope())));

    // Assert
    assert_eq!(
        output.own_pending_posts,
        listed(&["01", "05", "06", "07", "08", "09"]),
        "nothing is shown twice without Central's page"
    );
    assert!(!output.result.succeeded());
    assert!(
        output
            .text
            .starts_with("Central unavailable: nothing was sent"),
        "{}",
        output.text
    );
}

#[test]
fn an_unreadable_outbox_says_pending_posts_are_unknown_and_keeps_central_s_answer() {
    // Arrange
    let port = Arc::new(
        FakeCentralToolPort::answering([Ok(page(vec![post_item(SHOWN_POST, THREAD)]))])
            .with_pending_posts([Err(LinkRefusal::OutboxUnavailable)]),
    );

    // Act
    let output = run(link_tools(port).list_posts(post_list(thread_scope())));

    // Assert
    assert_eq!(
        output.own_pending_posts,
        Some(OwnPendingPosts::Unavailable {
            code: LinkRefusal::OutboxUnavailable
        })
    );
    assert!(
        output.result.succeeded(),
        "Central's page still answers the read"
    );
    assert!(
        output
            .text
            .contains("Your pending posts are unknown: this Mac's outbox could not be read"),
        "{}",
        output.text
    );
}

#[test]
fn an_unadmitted_caller_or_an_unready_router_reads_no_outbox() {
    // Arrange
    let unknown = PostListArguments {
        caller_session_id: "someone-else".parse().unwrap(),
        ..post_list(thread_scope())
    };
    let admitting = Arc::new(FakeCentralToolPort::default().with_pending_posts([Ok(outbox())]));
    let not_ready = Arc::new(FakeCentralToolPort::not_ready(
        LinkRefusal::RouterNotReady {
            state: MessageFrontRefusal::Starting,
        },
    ));

    // Act
    let refused_caller = run(link_tools(admitting.clone()).list_posts(unknown));
    let refused_router = run(link_tools(not_ready.clone()).list_posts(post_list(thread_scope())));

    // Assert
    for (output, port) in [(refused_caller, admitting), (refused_router, not_ready)] {
        assert_eq!(output.own_pending_posts, None, "{output:?}");
        assert!(port.pending_reads().is_empty());
        assert!(port.submitted().is_empty());
    }
}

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

fn confirmed_at(number: u64, position: u64) -> PendingPostState {
    PendingPostState::Confirmed {
        post_id: history_post_id(number).parse().unwrap(),
        position: ChangePosition::try_from(position).unwrap(),
    }
}

fn page_with_next(items: Vec<Value>, order: &str, next_position: u64) -> CentralSubmission {
    CentralSubmission::Answered(workspace_reply(
        json!({"kind":"done","answer":{"kind":"page",
        "items":items,"nextCursor":{"order":order,"position":next_position}}}),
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

#[test]
fn a_short_newest_first_page_lists_no_confirmed_history_older_than_its_window() {
    // Arrange: 100 posts confirmed at positions 1..=100; the newest-first page of five shows
    // 96..=100 and more remain. One post landed at 105 after the read; two are still on
    // their way.
    let mut outbox: Vec<PendingThreadPost> = (1..=100)
        .map(|number| history_post(number, confirmed_at(number, number)))
        .collect();
    outbox.push(history_post(105, confirmed_at(105, 105)));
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
        FakeCentralToolPort::answering([Ok(page_with_next(items, "newestFirst", 96))])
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
        [105, 200, 201]
            .map(|number| outbox
                .iter()
                .find(|post| post
                    .request_id
                    .as_str()
                    .ends_with(&format!("{number:012x}")))
                .unwrap()
                .request_id
                .as_str()
                .to_owned())
            .to_vec(),
        "only the post confirmed after the read and the two on their way are listed"
    );
}

#[test]
fn a_continued_oldest_first_page_lists_only_confirmed_posts_missing_inside_its_window() {
    // Arrange: the page continues after position 10 and reaches 15 with more to come. Posts
    // confirmed at 5 and 20 lie outside it; 12 is shown; 13 lies inside but is missing, so it
    // landed after the read.
    let outbox: Vec<PendingThreadPost> = [5, 12, 13, 20]
        .into_iter()
        .map(|number| history_post(number, confirmed_at(number, number)))
        .collect();
    let port = Arc::new(
        FakeCentralToolPort::answering([Ok(page_with_next(
            vec![post_item(&history_post_id(12), THREAD)],
            "oldestFirst",
            15,
        ))])
        .with_pending_posts([Ok(outbox.clone())]),
    );
    let arguments = PostListArguments {
        cursor: ListCursor::start(ListOrder::OldestFirst)
            .continue_past(ChangePosition::try_from(10).unwrap()),
        ..post_list(thread_scope())
    };

    // Act
    let output = run(link_tools(port).list_posts(arguments));

    // Assert
    assert_eq!(
        request_ids(output.own_pending_posts),
        vec![outbox[2].request_id.as_str().to_owned()]
    );
}

/// Draws an outbox of posts to two threads in two workspaces, in drawn states.
fn draw_outbox(
    case: &hegel::TestCase,
    threads: &[ThreadId; 2],
    spaces: &[WorkspaceId; 2],
) -> Vec<PendingThreadPost> {
    let count = case.draw(gs::integers::<usize>().min_value(0).max_value(8));
    (0..count)
        .map(|index| {
            let post_id: PostId = draw_id(case, "019f0000-0000-7000-8012");
            let state = match case.draw(gs::integers::<u8>().min_value(0).max_value(4)) {
                0 => PendingPostState::InOutbox {
                    body: body("drawn"),
                },
                1 => PendingPostState::SentAwaitingConfirmation {
                    body: body("drawn"),
                },
                2 => PendingPostState::Confirmed {
                    post_id,
                    position: ChangePosition::try_from(3).unwrap(),
                },
                3 => PendingPostState::Refused {
                    reason: MessageWriteRefusal::RequestIdConflict,
                },
                _ => PendingPostState::Ended {
                    reason: RequestEndReason::NotConfirmedWithin15Minutes,
                },
            };
            PendingThreadPost {
                request_id: format!("019f0000-0000-7000-8013-{index:012x}")
                    .parse()
                    .unwrap(),
                workspace_id: case
                    .draw(gs::booleans())
                    .then(|| spaces[usize::from(case.draw(gs::booleans()))].clone()),
                thread_id: threads[usize::from(case.draw(gs::booleans()))].clone(),
                flush_at: "2026-11-28T12:01:00Z".parse().unwrap(),
                state,
            }
        })
        .collect()
}

#[hegel::test(test_cases = 100)]
fn a_thread_page_lists_exactly_the_covered_posts_not_on_the_page_in_outbox_order(
    case: hegel::TestCase,
) {
    // Arrange
    let threads: [ThreadId; 2] = [THREAD.parse().unwrap(), OTHER_THREAD.parse().unwrap()];
    let spaces: [WorkspaceId; 2] = [WORKSPACE.parse().unwrap(), OTHER_WORKSPACE.parse().unwrap()];
    let outbox = draw_outbox(&case, &threads, &spaces);
    // Central's page shows a drawn subset of the confirmed posts.
    let on_page: Vec<PostId> = outbox
        .iter()
        .filter_map(|post| match &post.state {
            PendingPostState::Confirmed { post_id, .. } => Some(post_id.clone()),
            _ => None,
        })
        .filter(|_| case.draw(gs::booleans()))
        .collect();
    let items = on_page
        .iter()
        .map(|post| post_item(post.as_str(), THREAD))
        .collect();
    let port = Arc::new(
        FakeCentralToolPort::answering([Ok(page(items))]).with_pending_posts([Ok(outbox.clone())]),
    );

    // Act
    let output = run(link_tools(port).list_posts(post_list(thread_scope())));

    // Assert: the rule, stated on its own terms.
    let expected = outbox
        .into_iter()
        .filter(|post| post.workspace_id.as_ref() == Some(&spaces[0]) && post.thread_id == threads[0])
        .filter(|post| {
            !matches!(&post.state, PendingPostState::Confirmed { post_id, .. } if on_page.contains(post_id))
        })
        .collect();
    assert_eq!(
        output.own_pending_posts,
        Some(OwnPendingPosts::Listed { posts: expected })
    );
}
