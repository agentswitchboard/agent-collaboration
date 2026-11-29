//! The inbox on its two scopes: a thread's own read mark hides that thread's acknowledged
//! changes from the workspace page, and a thread page reads one followed thread after the
//! later of the two marks.
use super::{InboxReads, InboxScope, ThreadChange, inbox_page, inbox_read_through};
use crate::fixtures::{context, id, member, thread};
use workspace_model::{
    Change, ChangeEvent, ChangePosition, ItemRef, MemberRole, ReadMark, ReadScope, Thread,
    ThreadMember,
};

const READER: u32 = 99;

fn position(value: u64) -> ChangePosition {
    ChangePosition::try_from(value).unwrap()
}

/// Two followed threads (8 and 18) and one the reader does not follow (28), each with a change
/// at the given positions.
fn board() -> (Vec<Thread>, Vec<ThreadMember>, Vec<ThreadChange>) {
    let followed = thread();
    let second = Thread {
        thread_id: id(18),
        ..thread()
    };
    let unfollowed = Thread {
        thread_id: id(28),
        creator: id(77),
        ..thread()
    };
    let mut second_member = member(id(READER), MemberRole::Participant);
    second_member.thread_id = id(18);
    let change = |thread: u32, at: u64| ThreadChange {
        thread_id: id(thread),
        change: Change {
            change_id: id(1000 + u32::try_from(at).unwrap()),
            position: position(at),
            item: ItemRef::Thread(id(thread)),
            actor: id(2),
            event: ChangeEvent::Updated,
        },
    };
    (
        vec![followed, second, unfollowed],
        vec![member(id(READER), MemberRole::Participant), second_member],
        vec![
            change(8, 1),
            change(18, 2),
            change(8, 3),
            change(28, 4),
            change(18, 5),
            change(8, 6),
        ],
    )
}

fn mark(scope: ReadScope, through: u64) -> ReadMark {
    ReadMark {
        read_mark_id: id(500 + u32::try_from(through).unwrap()),
        actor_identity_id: id(READER),
        scope,
        through_position: position(through),
    }
}

fn positions(scope: InboxScope<'_>, marks: &[ReadMark], after: u64, limit: u32) -> Vec<u64> {
    let (threads, memberships, changes) = board();
    let mut reader = context();
    reader.actor = id(READER);
    inbox_page(
        &reader,
        InboxReads {
            threads: &threads,
            memberships: &memberships,
            changes: &changes,
            current_items: &[],
            marks,
        },
        scope,
        position(after),
        limit,
    )
    .into_iter()
    .map(|entry| entry.position.get())
    .collect()
}

#[test]
fn a_thread_mark_removes_that_thread_s_acknowledged_changes_from_the_workspace_inbox() {
    // Arrange
    let marks = [mark(ReadScope::Thread { thread_id: id(8) }, 3)];

    // Act
    let unmarked = positions(InboxScope::Workspace, &[], 0, 10);
    let marked = positions(InboxScope::Workspace, &marks, 0, 10);

    // Assert
    assert_eq!(
        unmarked,
        vec![1, 2, 3, 5, 6],
        "every followed change, none of thread 28"
    );
    assert_eq!(
        marked,
        vec![2, 5, 6],
        "thread 8 through 3 is read; its newer 6 stays"
    );
}

#[test]
fn a_thread_page_reads_one_followed_thread_after_the_later_mark_and_after() {
    // Arrange
    let thread_marked = [
        mark(ReadScope::Inbox, 1),
        mark(ReadScope::Thread { thread_id: id(8) }, 3),
    ];
    let inbox_marked = [
        mark(ReadScope::Inbox, 5),
        mark(ReadScope::Thread { thread_id: id(8) }, 1),
    ];
    let eight = id(8);
    let unfollowed = id(28);

    // Act
    let whole = positions(InboxScope::Thread(&eight), &[], 0, 10);
    let after_thread_mark = positions(InboxScope::Thread(&eight), &thread_marked, 0, 10);
    let after_inbox_mark = positions(InboxScope::Thread(&eight), &inbox_marked, 0, 10);
    let paged = positions(InboxScope::Thread(&eight), &[], 1, 1);
    let not_followed = positions(InboxScope::Thread(&unfollowed), &[], 0, 10);

    // Assert
    assert_eq!(whole, vec![1, 3, 6]);
    assert_eq!(after_thread_mark, vec![6]);
    assert_eq!(after_inbox_mark, vec![6]);
    assert_eq!(paged, vec![3], "after 1, one per page");
    assert_eq!(
        not_followed,
        Vec::<u64>::new(),
        "an unfollowed thread pages nothing"
    );
}

#[test]
fn a_thread_page_reports_the_later_of_the_two_marks_as_read_through() {
    // Arrange
    let marks = [
        mark(ReadScope::Inbox, 2),
        mark(ReadScope::Thread { thread_id: id(8) }, 4),
    ];
    let eight = id(8);
    let eighteen = id(18);

    // Act
    let workspace = inbox_read_through(&marks, &id(READER), InboxScope::Workspace);
    let own_mark = inbox_read_through(&marks, &id(READER), InboxScope::Thread(&eight));
    let no_mark = inbox_read_through(&marks, &id(READER), InboxScope::Thread(&eighteen));

    // Assert
    assert_eq!(workspace, position(2));
    assert_eq!(own_mark, position(4));
    assert_eq!(
        no_mark,
        position(2),
        "a thread without its own mark reads after the inbox's"
    );
}
