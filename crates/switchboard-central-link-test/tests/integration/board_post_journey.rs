//! One enrolled Mac and native Tokio Central on one manual clock: a thread post through the
//! real MessageFront, custody and SQLite outbox, as the board tools see it through the Central
//! port. Before the minute mark the post is the author's pending post and request status says
//! so; after the flush Central's page holds it under the same post ID the outbox reports as
//! confirmed, which is what lets a thread read drop it from the pending list. A second
//! session on the same Mac sees neither the post's status nor its pending entry.
//!
//! The tests enter at the Central port with fixture-admitted sessions, below the service, MCP
//! and CLI. The 15-minute endings are custody's own cases (`write_cutoff_faults`).
#![expect(
    clippy::panic,
    reason = "The integration fixture reports the exact unexpected wire or tool outcome."
)]

use std::sync::Arc;

use central_link_client::WelcomeClockAnchor;
use central_link_protocol::ReplyPayload;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_tokio::test_support::start_machine_link_fixture;
use collaboration_protocol::central_tool_port::{
    CentralSubmission, CentralToolPayload, CentralToolPort, RequestScope,
};
use collaboration_protocol::outgoing_write_tools::{
    MessageWriteRefusal, PendingPostState, PendingThreadPost, RequestStatus,
};
use router_clock::{ManualClock, RuntimeClock};
use runtime_primitives::SyncTime;
use switchboard_message_custody::flush_clock::{FlushJitter, MachineFlushJitter, wake_for_mark};
use switchboard_message_system::{CloseReport, MessageFront, test_support::AdmittedLocalSession};
use workspace_ids::{AreaId, PostId, RequestId, SessionRef, ThreadId, WorkspaceId};
use workspace_model::{
    ItemRef, ItemView, ListCursor, ListOrder, ListQuery, PageLimit, PostScope, PostText,
    RefusalReason, WorkspaceAnswer, WorkspaceOperation, WorkspaceReply, WorkspaceRequest,
    WorkspaceResult,
};

use super::{
    custody_journey::next_flush,
    first_message_local::{EnrolledFixtureMac, move_clock},
    message_unit_fixture::{EPOCH, KnownRecipient},
};

const POST_REQUEST: &str = "019f0000-0000-7000-8000-00000000ce21";
const REFUSED_REQUEST: &str = "019f0000-0000-7000-8000-00000000ce22";
const POST_TEXT: &str = "Draft ready for review";
const FIRST_POST: &str = "Opening the release thread";

fn request(id: u8) -> RequestId {
    format!("019f0000-0000-7000-8000-00000000ce{id:02x}")
        .parse()
        .unwrap()
}

/// One workspace operation through the Central port, as a tool submits it.
async fn submit(
    front: &MessageFront,
    caller: &AdmittedLocalSession,
    workspace: Option<&WorkspaceId>,
    request_id: Option<RequestId>,
    operation: WorkspaceOperation,
) -> CentralSubmission {
    front
        .submit(
            caller,
            CentralToolPayload::Workspace(WorkspaceRequest {
                request_id,
                workspace_id: workspace.cloned(),
                operation,
            }),
        )
        .await
        .unwrap()
}

fn done(submission: CentralSubmission) -> WorkspaceAnswer {
    let CentralSubmission::Answered(ReplyPayload::Workspace(WorkspaceReply {
        result: WorkspaceResult::Done(answer),
        ..
    })) = submission
    else {
        panic!("Central did not apply the request: {submission:?}");
    };
    answer
}

fn created(submission: CentralSubmission) -> ItemRef {
    let WorkspaceAnswer::Created { item, .. } = done(submission) else {
        panic!("Central did not create the item");
    };
    item
}

/// A workspace this Mac may serve, with one area and one thread its session created.
async fn board(
    central: &collaboration_central_tokio::test_support::MachineLinkFixture,
    front: &MessageFront,
    author: &AdmittedLocalSession,
) -> (WorkspaceId, ThreadId) {
    let WorkspaceAnswer::WorkspaceCreated { workspace } = done(
        submit(
            front,
            author,
            None,
            Some(request(1)),
            WorkspaceOperation::CreateWorkspace {
                name: "Release board".to_owned().try_into().unwrap(),
            },
        )
        .await,
    ) else {
        panic!("Central did not create the workspace");
    };
    let workspace = workspace.workspace_id;
    let runtime = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap();
    let allowance = StatementBatch {
        statements: vec![GuardedStatement {
            statement: Statement {
                sql: collaboration_central_conformance::REPLACE_FIXTURE_ALLOWANCES_SQL,
                args: vec![
                    SqlValue::Text(serde_json::to_string(&vec![workspace.clone()]).unwrap()),
                    SqlValue::Text(author.address().machine_id.to_string()),
                ],
            },
            expect: RowExpectation::Exactly(1),
        }],
        alarm: AlarmUpdate::Unchanged,
    };
    assert!(matches!(
        runtime
            .runtime()
            .statement_host()
            .run_batch(allowance)
            .await
            .unwrap(),
        BatchOutcome::Applied { .. }
    ));
    let ItemRef::Area(area) = created(
        submit(
            front,
            author,
            Some(&workspace),
            Some(request(2)),
            WorkspaceOperation::CreateArea {
                name: "Releases".to_owned().try_into().unwrap(),
                description: "Release coordination".to_owned().try_into().unwrap(),
            },
        )
        .await,
    ) else {
        panic!("Central did not create an area");
    };
    let thread = create_thread(front, author, &workspace, &area, request(3)).await;
    (workspace, thread)
}

async fn create_thread(
    front: &MessageFront,
    author: &AdmittedLocalSession,
    workspace: &WorkspaceId,
    area: &AreaId,
    request_id: RequestId,
) -> ThreadId {
    let ItemRef::Thread(thread) = created(
        submit(
            front,
            author,
            Some(workspace),
            Some(request_id),
            WorkspaceOperation::CreateThread {
                area_id: area.clone(),
                title: "Release 0.2".to_owned().try_into().unwrap(),
                body: FIRST_POST.to_owned().try_into().unwrap(),
                addressees: vec![],
            },
        )
        .await,
    ) else {
        panic!("Central did not create a thread");
    };
    thread
}

/// The thread's posts in Central, oldest first.
async fn thread_posts(
    front: &MessageFront,
    reader: &AdmittedLocalSession,
    workspace: &WorkspaceId,
    thread: &ThreadId,
) -> Vec<(PostId, String)> {
    let WorkspaceAnswer::Page { items, .. } = done(
        submit(
            front,
            reader,
            Some(workspace),
            None,
            WorkspaceOperation::List {
                query: ListQuery::Posts {
                    scope: PostScope::Thread {
                        thread_id: thread.clone(),
                    },
                },
                cursor: ListCursor::start(ListOrder::OldestFirst),
                limit: PageLimit::try_from(20).unwrap(),
            },
        )
        .await,
    ) else {
        panic!("Central did not answer with a page");
    };
    items
        .into_iter()
        .map(|item| match item {
            ItemView::Post(post) => (post.post_id, post.body.as_str().to_owned()),
            other => panic!("a post page held {other:?}"),
        })
        .collect()
}

async fn status(
    front: &MessageFront,
    caller: &AdmittedLocalSession,
    request_id: &RequestId,
    scope: RequestScope,
) -> RequestStatus {
    front
        .request_status(caller, request_id.clone(), scope)
        .await
        .unwrap()
}

/// Moves the clock to this Mac's wake for `mark` and returns the flush custody reports.
async fn flush_at(
    clock: &ManualClock,
    anchor: WelcomeClockAnchor,
    author: &AdmittedLocalSession,
    mark: SyncTime,
    events: &mut tokio::sync::mpsc::UnboundedReceiver<
        switchboard_message_custody::custody_task::CustodyTaskEvent,
    >,
) -> switchboard_message_custody::outbox_dispatch::FlushReport {
    let wake = wake_for_mark(
        anchor,
        mark,
        MachineFlushJitter::new(&author.address().machine_id).jitter_millis(mark),
    );
    clock.not_due_check_now(wake).await;
    move_clock(clock, wake);
    next_flush(events).await
}

#[tokio::test]
async fn a_post_is_the_author_s_own_pending_post_until_central_holds_it_under_the_same_id() {
    // Arrange
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_machine_link_fixture(clock.clone()).await.unwrap();
    let enrolled = EnrolledFixtureMac::enroll(
        &central,
        "poster-mac",
        "019f0000-0000-7000-8000-00000000ce11".parse().unwrap(),
    )
    .await;
    let author_address = enrolled.address.clone();
    let mut mac = enrolled
        .start(
            &central,
            Arc::new(KnownRecipient(author_address.session_id.clone())),
            None,
        )
        .await;
    let anchor = WelcomeClockAnchor {
        central_time: clock.utc_now(),
        observed_at: clock.monotonic_now(),
    };
    let author = AdmittedLocalSession::admitted_by_local_session_directory(author_address.clone());
    let neighbour = AdmittedLocalSession::admitted_by_local_session_directory(SessionRef {
        machine_id: author_address.machine_id.clone(),
        session_id: "neighbour-session".parse().unwrap(),
    });
    let front = mac.front.clone();
    let (workspace, thread) = board(&central, &front, &author).await;
    let post_request: RequestId = POST_REQUEST.parse().unwrap();
    let in_workspace = RequestScope::Workspace(workspace.clone());

    // Act: the post goes into the outbox.
    let kept = submit(
        &front,
        &author,
        Some(&workspace),
        Some(post_request.clone()),
        WorkspaceOperation::ThreadPost {
            thread_id: thread.clone(),
            body: PostText::try_from(POST_TEXT.to_owned()).unwrap(),
            addressees: vec![],
        },
    )
    .await;

    // Assert: in the outbox, the author's pending post, not yet in Central's page.
    let CentralSubmission::InOutbox {
        request_id,
        flush_at: mark,
    } = &kept
    else {
        panic!("the post was not kept in the outbox: {kept:?}");
    };
    assert_eq!(request_id, &post_request);
    assert_eq!(mark.to_rfc3339(), "2030-03-17T17:47:00+00:00");
    assert_eq!(
        status(&front, &author, &post_request, in_workspace.clone()).await,
        RequestStatus::InOutbox { flush_at: *mark }
    );
    assert_eq!(
        status(&front, &neighbour, &post_request, in_workspace.clone()).await,
        RequestStatus::NotFound,
        "another session's write is not found"
    );
    assert_eq!(
        status(&front, &author, &post_request, RequestScope::Organization).await,
        RequestStatus::NotFound,
        "a workspace write is not found in the organization's scope"
    );
    let pending_post = |state| PendingThreadPost {
        request_id: post_request.clone(),
        workspace_id: Some(workspace.clone()),
        thread_id: thread.clone(),
        flush_at: *mark,
        state,
    };
    assert_eq!(
        front.pending_thread_posts(&author).await.unwrap(),
        vec![pending_post(PendingPostState::InOutbox {
            body: PostText::try_from(POST_TEXT.to_owned()).unwrap(),
        })]
    );
    assert_eq!(
        front.pending_thread_posts(&neighbour).await.unwrap(),
        vec![]
    );
    let before = thread_posts(&front, &author, &workspace, &thread).await;
    assert_eq!(
        before
            .iter()
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>(),
        vec![FIRST_POST]
    );

    // Act: the minute mark passes and custody flushes the outbox.
    let report = flush_at(
        &clock,
        anchor,
        &author,
        SyncTime::from_unix_millis(mark.timestamp_millis()),
        &mut mac.events,
    )
    .await;

    // Assert: Central holds the post, under the ID the outbox reports as confirmed.
    assert!(report.issues.is_empty(), "{:?}", report.issues);
    let [answer] = report.answered.as_slice() else {
        panic!("expected one answered write: {report:?}");
    };
    assert_eq!(answer.request, post_request);
    let RequestStatus::Answered { reply } =
        status(&front, &author, &post_request, in_workspace.clone()).await
    else {
        panic!("the post's status did not settle to Central's answer");
    };
    assert_eq!(
        reply, answer.reply,
        "the status is Central's retained answer"
    );
    let pending = front.pending_thread_posts(&author).await.unwrap();
    let [
        PendingThreadPost {
            state: PendingPostState::Confirmed { post_id, .. },
            ..
        },
    ] = pending.as_slice()
    else {
        panic!("the author's post did not read as confirmed: {pending:?}");
    };
    let after = thread_posts(&front, &author, &workspace, &thread).await;
    assert_eq!(
        after,
        vec![before[0].clone(), (post_id.clone(), POST_TEXT.to_owned()),],
        "Central's page holds the post once, under the confirmed ID"
    );
    assert_eq!(
        status(&front, &neighbour, &post_request, in_workspace).await,
        RequestStatus::NotFound
    );

    assert_eq!(mac.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}

#[tokio::test]
async fn a_post_central_refuses_reads_as_refused_with_central_s_reason() {
    // Arrange
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_machine_link_fixture(clock.clone()).await.unwrap();
    let enrolled = EnrolledFixtureMac::enroll(
        &central,
        "refused-mac",
        "019f0000-0000-7000-8000-00000000ce12".parse().unwrap(),
    )
    .await;
    let author_address = enrolled.address.clone();
    let mut mac = enrolled
        .start(
            &central,
            Arc::new(KnownRecipient(author_address.session_id.clone())),
            None,
        )
        .await;
    let anchor = WelcomeClockAnchor {
        central_time: clock.utc_now(),
        observed_at: clock.monotonic_now(),
    };
    let author = AdmittedLocalSession::admitted_by_local_session_directory(author_address);
    let front = mac.front.clone();
    let (workspace, thread) = board(&central, &front, &author).await;
    done(
        submit(
            &front,
            &author,
            Some(&workspace),
            Some(request(4)),
            WorkspaceOperation::ResolveThread {
                thread_id: thread.clone(),
                closing_post: None,
            },
        )
        .await,
    );
    let refused_request: RequestId = REFUSED_REQUEST.parse().unwrap();

    // Act
    let kept = submit(
        &front,
        &author,
        Some(&workspace),
        Some(refused_request.clone()),
        WorkspaceOperation::ThreadPost {
            thread_id: thread.clone(),
            body: PostText::try_from(POST_TEXT.to_owned()).unwrap(),
            addressees: vec![],
        },
    )
    .await;
    let CentralSubmission::InOutbox { flush_at: mark, .. } = kept else {
        panic!("the post was not kept in the outbox: {kept:?}");
    };
    let report = flush_at(
        &clock,
        anchor,
        &author,
        SyncTime::from_unix_millis(mark.timestamp_millis()),
        &mut mac.events,
    )
    .await;

    // Assert
    assert!(report.issues.is_empty(), "{:?}", report.issues);
    assert_eq!(
        status(
            &front,
            &author,
            &refused_request,
            RequestScope::Workspace(workspace.clone())
        )
        .await,
        RequestStatus::Refused {
            reason: MessageWriteRefusal::CentralWorkspace(RefusalReason::ThreadResolved {
                thread_id: thread.clone(),
            }),
        },
        "a refused post is never silently dropped"
    );
    assert_eq!(
        thread_posts(&front, &author, &workspace, &thread)
            .await
            .len(),
        1,
        "nothing was posted"
    );

    assert_eq!(mac.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}

#[tokio::test]
async fn a_post_that_cannot_leave_within_15_minutes_reads_as_ended_and_stays_listed() {
    // Arrange
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_machine_link_fixture(clock.clone()).await.unwrap();
    let enrolled = EnrolledFixtureMac::enroll(
        &central,
        "offline-mac",
        "019f0000-0000-7000-8000-00000000ce13".parse().unwrap(),
    )
    .await;
    let author_address = enrolled.address.clone();
    let mut mac = enrolled
        .start(
            &central,
            Arc::new(KnownRecipient(author_address.session_id.clone())),
            None,
        )
        .await;
    let author = AdmittedLocalSession::admitted_by_local_session_directory(author_address);
    let front = mac.front.clone();
    let (workspace, thread) = board(&central, &front, &author).await;
    let unsent: RequestId = "019f0000-0000-7000-8000-00000000ce23".parse().unwrap();
    let kept = submit(
        &front,
        &author,
        Some(&workspace),
        Some(unsent.clone()),
        WorkspaceOperation::ThreadPost {
            thread_id: thread.clone(),
            body: PostText::try_from(POST_TEXT.to_owned()).unwrap(),
            addressees: vec![],
        },
    )
    .await;
    let CentralSubmission::InOutbox { flush_at: mark, .. } = kept else {
        panic!("the post was not kept in the outbox: {kept:?}");
    };
    // Central goes away before the mark, so the post can never leave this Mac.
    central.close().await.unwrap();

    // Act: past the write's 15-minute end, on the one injected clock.
    clock
        .advance(std::time::Duration::from_secs(15 * 60 + 1))
        .unwrap();
    loop {
        match mac.events.recv().await.unwrap() {
            switchboard_message_custody::custody_task::CustodyTaskEvent::Flush(report)
                if report.ended.iter().any(|ended| ended.request_id == unsent) =>
            {
                break;
            }
            switchboard_message_custody::custody_task::CustodyTaskEvent::Failed(failure) => {
                panic!("custody failed before ending the write: {failure:?}");
            }
            _ => {}
        }
    }

    // Assert: ended, not dropped, on both reads.
    assert_eq!(
        status(&front, &author, &unsent, RequestScope::Workspace(workspace.clone())).await,
        RequestStatus::Ended {
            reason: collaboration_protocol::outgoing_write_tools::RequestEndReason::NotSentWithin15Minutes,
        }
    );
    assert_eq!(
        front.pending_thread_posts(&author).await.unwrap(),
        vec![PendingThreadPost {
            request_id: unsent,
            workspace_id: Some(workspace),
            thread_id: thread,
            flush_at: mark,
            state: PendingPostState::Ended {
                reason: collaboration_protocol::outgoing_write_tools::RequestEndReason::NotSentWithin15Minutes,
            },
        }],
        "the ended post stays listed with its reason, without its text"
    );

    assert_eq!(mac.system.close().await, CloseReport::Closed);
}
