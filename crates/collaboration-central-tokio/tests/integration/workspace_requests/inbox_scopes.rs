//! The inbox on its two scopes against this Central host: pages in each scope, an
//! acknowledgement on each scope followed by a fetch where the acknowledged changes are gone and
//! a newer change stays unread, and a removed link on a followed post kept in the inbox.
use super::*;

fn inbox(thread_id: Option<m::ThreadId>, after: Option<u64>, limit: u16) -> m::WorkspaceOperation {
    m::WorkspaceOperation::Inbox {
        thread_id,
        after: after.map(|position| position.try_into().unwrap()),
        limit: limit.try_into().unwrap(),
    }
}

/// One inbox page: its change positions, where the next page starts, and its read mark.
fn page(reply: m::WorkspaceReply) -> (Vec<u64>, Option<u64>, u64) {
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Inbox {
        entries,
        next_after_position,
        read_through,
    }) = reply.result
    else {
        panic!("inbox: {reply:?}");
    };
    (
        entries.iter().map(|row| row.position.get()).collect(),
        next_after_position.map(m::ChangePosition::get),
        read_through.get(),
    )
}

async fn post(f: &Fixture, request: u32, thread: &m::ThreadId) -> m::ItemRef {
    created(
        f.call(
            request,
            m::WorkspaceOperation::ThreadPost {
                thread_id: thread.clone(),
                body: "Post".to_owned().try_into().unwrap(),
                addressees: vec![],
            },
        )
        .await,
    )
}

async fn mark(f: &Fixture, request: u32, scope: m::ReadScope, through: u64) {
    let reply = f
        .call(
            request,
            m::WorkspaceOperation::MarkRead {
                scope,
                through: through.try_into().unwrap(),
            },
        )
        .await;
    assert!(
        matches!(
            reply.result,
            m::WorkspaceResult::Done(m::WorkspaceAnswer::Marked { .. })
        ),
        "{reply:?}"
    );
}

#[tokio::test]
async fn both_inbox_scopes_page_and_each_acknowledgement_hides_only_what_it_covers() {
    // Arrange: positions are area 1; thread A 2 and its first post 3; thread B 4 and its
    // first post 5; then posts A 6, B 7, A 8.
    let f = Fixture::new().await;
    let area = f.area(1300).await;
    let first = f.thread(1301, area.clone()).await;
    let second = f.thread(1302, area).await;
    post(&f, 1303, &first).await;
    post(&f, 1304, &second).await;
    post(&f, 1305, &first).await;

    // Act: page both scopes two at a time.
    let workspace_first = page(f.call(0, inbox(None, None, 2)).await);
    let workspace_next = page(f.call(0, inbox(None, workspace_first.1, 2)).await);
    let thread_first = page(f.call(0, inbox(Some(first.clone()), None, 2)).await);
    let thread_next = page(
        f.call(0, inbox(Some(first.clone()), thread_first.1, 2))
            .await,
    );

    // Assert: each scope pages in position order and hands over where to continue.
    assert_eq!(workspace_first, (vec![2, 3], Some(3), 0));
    assert_eq!(workspace_next, (vec![4, 5], Some(5), 0));
    assert_eq!(thread_first, (vec![2, 3], Some(3), 0));
    assert_eq!(thread_next, (vec![6, 8], None, 0));

    // Act: acknowledge thread A through 6; a newer A change (8) stays unread.
    mark(
        &f,
        1306,
        m::ReadScope::Thread {
            thread_id: first.clone(),
        },
        6,
    )
    .await;
    let after_thread_mark = page(f.call(0, inbox(None, None, 10)).await);
    let thread_after_mark = page(f.call(0, inbox(Some(first.clone()), None, 10)).await);

    // Assert: A's acknowledged changes are gone from both scopes; B's stay.
    assert_eq!(after_thread_mark, (vec![4, 5, 7, 8], None, 0));
    assert_eq!(
        thread_after_mark,
        (vec![8], None, 6),
        "a thread page reads after its mark"
    );

    // Act: acknowledge the workspace inbox through 7.
    mark(&f, 1307, m::ReadScope::Inbox, 7).await;
    let after_inbox_mark = page(f.call(0, inbox(None, None, 10)).await);
    let second_after_inbox_mark = page(f.call(0, inbox(Some(second), None, 10)).await);

    // Assert: only the change after both marks is unread.
    assert_eq!(after_inbox_mark, (vec![8], None, 7));
    assert_eq!(second_after_inbox_mark, (vec![], None, 7));
    f.host.close().await;
}

#[tokio::test]
async fn a_removed_link_on_a_followed_post_stays_in_both_inbox_scopes_as_removed() {
    // Arrange
    let f = Fixture::new().await;
    let area = f.area(1320).await;
    let thread = f.thread(1321, area).await;
    let m::ItemRef::Post(post_id) = post(&f, 1322, &thread).await else {
        panic!("post");
    };
    let link = created(
        f.call(
            1323,
            m::WorkspaceOperation::AddLink {
                source: m::ReferenceSource::Post(post_id),
                url: "literal".to_owned(),
                title: "Link".to_owned(),
                details: None,
            },
        )
        .await,
    );
    let m::ItemRef::Link(link_id) = &link else {
        panic!("link");
    };
    let removed = f
        .call(
            1324,
            m::WorkspaceOperation::RemoveLink {
                link_id: link_id.clone(),
            },
        )
        .await;
    assert!(
        matches!(removed.result, m::WorkspaceResult::Done(_)),
        "{removed:?}"
    );

    for scope in [None, Some(thread.clone())] {
        // Act
        let reply = f.call(0, inbox(scope.clone(), None, 20)).await;

        // Assert
        let m::WorkspaceResult::Done(m::WorkspaceAnswer::Inbox { entries, .. }) = reply.result
        else {
            panic!("inbox: {reply:?}");
        };
        assert!(
            entries
                .iter()
                .any(|row| row.change.event == m::ChangeEvent::Removed
                    && row.item == m::ItemView::Removed { item: link.clone() }),
            "{scope:?}: {entries:?}"
        );
    }
    f.host.close().await;
}
