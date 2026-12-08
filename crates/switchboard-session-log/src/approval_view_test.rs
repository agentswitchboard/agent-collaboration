use std::collections::BTreeMap;

use crate::{
    ApprovalView, ApprovalViewEntry, CentralApprovalList, CentralApprovalState, StoredApprovalWait,
    WaitLocalState, merge_approval_view,
};

fn wait(private_ref: &str, local_state: WaitLocalState) -> StoredApprovalWait {
    StoredApprovalWait {
        private_ref: private_ref.to_owned(),
        history_id: crate::SessionLogHistoryId::from_stored(
            "01930000-0000-7000-8000-000000000001".to_owned(),
        )
        .expect("a UUIDv7 history id"),
        turn_id: None,
        item_id: None,
        router_run_id: "run".to_owned(),
        local_state,
    }
}

#[test]
fn central_decides_what_is_waiting_and_the_log_only_says_this_mac_stopped_waiting() {
    let central = CentralApprovalList::Listed(BTreeMap::from([
        ("decided".to_owned(), CentralApprovalState::Decided),
        ("closed-here".to_owned(), CentralApprovalState::Waiting),
        ("open-here".to_owned(), CentralApprovalState::Waiting),
    ]));
    let log = [
        wait("decided", WaitLocalState::Open),
        wait("closed-here", WaitLocalState::Closed),
        wait("open-here", WaitLocalState::Open),
        wait("only-in-the-log", WaitLocalState::Open),
    ];

    let view = merge_approval_view(&central, &log);

    assert_eq!(
        view,
        ApprovalView::Listed(vec![
            ApprovalViewEntry::NoLongerWaiting {
                private_ref: "closed-here".to_owned()
            },
            ApprovalViewEntry::Waiting {
                private_ref: "open-here".to_owned()
            },
        ]),
        "a decided approval is never pending, and the log is never read as a pending list"
    );
}

#[test]
fn central_unavailable_is_answered_unavailable_never_empty() {
    let view = merge_approval_view(
        &CentralApprovalList::Unavailable,
        &[wait("open-here", WaitLocalState::Open)],
    );

    assert_eq!(view, ApprovalView::Unavailable);
}
