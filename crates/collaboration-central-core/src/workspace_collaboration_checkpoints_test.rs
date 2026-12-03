use super::{NoticeItemKind, classify_notice_item_kind};
use workspace_ids::{LinkId, PostId, ProjectId, ReferenceId, ThreadId, WorkLogEntryId};
use workspace_model::ItemRef;

fn id<T: std::str::FromStr>(tail: u16) -> T
where
    T::Err: std::fmt::Debug,
{
    format!("019f0000-0000-7000-8000-00000000{tail:04x}")
        .parse()
        .unwrap()
}

#[test]
fn private_items_with_invited_thread_id_never_classify_as_thread() {
    let invited: ThreadId = id(1);
    let other: ThreadId = id(2);
    let post: PostId = id(3);
    let project: ProjectId = id(4);
    let work_log: WorkLogEntryId = id(5);
    let link: LinkId = id(6);
    let reference: ReferenceId = id(7);

    assert_eq!(
        classify_notice_item_kind(&ItemRef::Thread(invited.clone()), None),
        NoticeItemKind::Thread(&invited)
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::Thread(invited.clone()), Some(&invited)),
        NoticeItemKind::Thread(&invited)
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::Thread(invited.clone()), Some(&other)),
        NoticeItemKind::InternalWorkLog
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::Post(post.clone()), Some(&invited)),
        NoticeItemKind::Thread(&invited)
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::Post(post), None),
        NoticeItemKind::InternalWorkLog
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::Link(link.clone()), Some(&invited)),
        NoticeItemKind::Thread(&invited)
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::Link(link), None),
        NoticeItemKind::InternalWorkLog
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::Reference(reference.clone()), Some(&invited)),
        NoticeItemKind::Thread(&invited)
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::Reference(reference), None),
        NoticeItemKind::InternalWorkLog
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::Project(project), Some(&invited)),
        NoticeItemKind::InternalProject
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::WorkLogEntry(work_log), Some(&invited)),
        NoticeItemKind::InternalWorkLog
    );
}
