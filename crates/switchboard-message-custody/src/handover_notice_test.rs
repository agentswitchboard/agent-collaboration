//! A board-notice claim covers every notice claimed for one session and words their changes
//! once; a direct claim keeps its count-only wording and its delivery cutoff.
use std::sync::Arc;

use router_clock::{ManualClock, RuntimeClock};
use switchboard_machine_core_store::{BoardNoticeHandoff, BoardNoticeHandoffRow};
use workspace_ids::WorkspaceId;
use workspace_model::{ChangeEvent, ChangePosition, ItemRef, Timestamp, central_mail::NoticeItem};

use super::{
    ClaimedNotice, EmptyNoticeClaim, MessageId, NoticeAttemptId, NoticeAuthority, SessionRef,
    WriteOutcomeSummary,
};

const FIRST_WORKSPACE: &str = "019f0000-0000-7000-8000-0000000000f1";
const SECOND_WORKSPACE: &str = "019f0000-0000-7000-8000-0000000000f2";

fn reader() -> SessionRef {
    SessionRef {
        machine_id: "019f0000-0000-7000-8000-0000000000aa".parse().unwrap(),
        session_id: "reader".to_owned().try_into().unwrap(),
    }
}

fn item(workspace: &str, index: u8) -> NoticeItem {
    NoticeItem {
        workspace_id: workspace.parse().unwrap(),
        thread_id: None,
        change_id: format!("019f0000-0000-7000-8001-{index:012x}")
            .parse()
            .unwrap(),
        position: ChangePosition::try_from(u64::from(index) + 1).unwrap(),
        item: ItemRef::Post(
            format!("019f0000-0000-7000-8002-{index:012x}")
                .parse()
                .unwrap(),
        ),
        actor: "019f0000-0000-7000-8000-0000000000ab".parse().unwrap(),
        event: ChangeEvent::Posted,
    }
}

fn notice(index: u8, items: Vec<NoticeItem>) -> BoardNoticeHandoffRow {
    BoardNoticeHandoffRow {
        message_id: format!("019f0000-0000-7000-8003-{index:012x}")
            .parse()
            .unwrap(),
        target: reader(),
        items,
        handoff: BoardNoticeHandoff::Waiting,
    }
}

fn board(clock: &ManualClock, notices: &[BoardNoticeHandoffRow]) -> ClaimedNotice {
    ClaimedNotice::board(
        reader(),
        NoticeAttemptId::mint(clock.utc_now()),
        notices,
        clock
            .monotonic_now()
            .after(std::time::Duration::from_secs(60)),
        Arc::new(NoticeAuthority::new()),
    )
    .unwrap()
}

#[test]
fn a_board_claim_words_its_change_count_and_workspaces_once_for_all_its_notices() {
    // Arrange
    let clock = ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap());
    let one = [notice(1, vec![item(FIRST_WORKSPACE, 1)])];
    let several = [
        notice(1, vec![item(FIRST_WORKSPACE, 1), item(SECOND_WORKSPACE, 2)]),
        notice(2, vec![item(FIRST_WORKSPACE, 3)]),
    ];

    // Act
    let single = board(&clock, &one);
    let combined = board(&clock, &several);

    // Assert
    assert_eq!(
        single.text(),
        format!(
            "You have 1 new board change in workspace {FIRST_WORKSPACE}. Read them with inbox_fetch."
        )
    );
    assert_eq!(
        combined.text(),
        format!(
            "You have 3 new board changes in workspaces {FIRST_WORKSPACE}, {SECOND_WORKSPACE}. Read them with inbox_fetch."
        )
    );
    assert_eq!(combined.count(), 2);
    assert_eq!(
        combined.board_notices(),
        several
            .iter()
            .map(|notice| notice.message_id.clone())
            .collect::<Vec<MessageId>>()
    );
    let workspace: WorkspaceId = FIRST_WORKSPACE.parse().unwrap();
    assert!(combined.text().contains(workspace.as_str()));
}

#[test]
fn an_empty_board_claim_or_a_notice_without_changes_is_refused_never_worded() {
    let clock = ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap());
    let claim = |notices: &[BoardNoticeHandoffRow]| {
        ClaimedNotice::board(
            reader(),
            NoticeAttemptId::mint(clock.utc_now()),
            notices,
            clock.monotonic_now(),
            Arc::new(NoticeAuthority::new()),
        )
    };
    assert!(claim(&[]).is_err());
    assert!(claim(&[notice(3, vec![])]).is_err());
    assert!(
        claim(&[notice(1, vec![item(FIRST_WORKSPACE, 1)]), notice(3, vec![])]).is_err(),
        "one empty notice refuses the whole claim"
    );
}

#[test]
fn a_board_claim_has_no_delivery_cutoff_and_a_direct_claim_keeps_its_own() {
    // Arrange
    let clock = ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap());
    let not_after = clock
        .monotonic_now()
        .after(std::time::Duration::from_secs(60));
    let cutoff: Timestamp = "2030-01-01T00:00:30Z".parse().unwrap();
    let direct = ClaimedNotice::new(
        reader(),
        NoticeAttemptId::mint(clock.utc_now()),
        vec!["019f0000-0000-7000-8003-000000000009".parse().unwrap()],
        not_after,
        cutoff,
        Arc::new(NoticeAuthority::new()),
    )
    .unwrap();
    let board = board(&clock, &[notice(1, vec![item(FIRST_WORKSPACE, 1)])]);
    let late: Timestamp = "2030-01-01T00:00:45Z".parse().unwrap();

    // Act / Assert
    assert!(!direct.can_take_at(&clock, late), "past the direct cutoff");
    assert!(direct.can_take_at(&clock, clock.utc_now()));
    assert!(
        board.can_take_at(&clock, late),
        "a board notice has no cutoff"
    );
    assert_eq!(
        direct.text(),
        "You have 1 new message. Read them with message_inbox."
    );
    assert!(direct.board_notices().is_empty());
}

#[test]
fn an_empty_outcome_summary_is_refused_and_a_filled_one_is_one_entry_without_a_cutoff() {
    // Arrange
    let clock = ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap());
    let claim = |summary: WriteOutcomeSummary| {
        ClaimedNotice::outcomes(
            reader(),
            NoticeAttemptId::mint(clock.utc_now()),
            summary,
            clock
                .monotonic_now()
                .after(std::time::Duration::from_secs(60)),
            Arc::new(NoticeAuthority::new()),
        )
    };
    let mut filled = WriteOutcomeSummary::default();
    filled.record_accepted("019f0000-0000-7000-8003-000000000011".parse().unwrap());
    let late: Timestamp = "2030-01-01T01:00:00Z".parse().unwrap();

    // Act
    let empty = claim(WriteOutcomeSummary::default());
    let entry = claim(filled.clone()).unwrap();

    // Assert
    assert!(matches!(empty, Err(EmptyNoticeClaim)));
    assert_eq!(entry.text(), "Outbox outcomes: 1 accepted.");
    assert_eq!(entry.write_outcomes(), Some(&filled));
    assert_eq!(entry.count(), 1);
    assert!(entry.board_notices().is_empty());
    assert!(entry.can_take_at(&clock, late), "an entry has no cutoff");
}
