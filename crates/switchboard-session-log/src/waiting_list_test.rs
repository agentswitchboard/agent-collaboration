use switchboard_session_payloads::CommandRefusalCode;

use super::WaitingList;
use crate::command_events::{
    AdmittedPart, AdmittedPrompt, CommandEndOutcome, CommandEvent, CommandReceipt, PromptVerb,
    QueuePauseReason, QueuedAuthority, ReceiptAction, WaitingEntryChange, WaitingState,
};

const FIRST: &str = "019f0000-0000-7000-8000-000000000101";
const SECOND: &str = "019f0000-0000-7000-8000-000000000102";
const SENDER: &str = "019f0000-0000-7000-8000-0000000000aa";

fn queued(order: u32, state: WaitingState) -> CommandEvent {
    CommandEvent::Queued {
        waiting_reason: None,
        receipt: CommandReceipt {
            sender: SENDER.parse().unwrap(),
            content_sha256: "0".repeat(64).parse().unwrap(),
            action: ReceiptAction::Prompt {
                prompt: AdmittedPrompt {
                    verb: PromptVerb::Queue,
                    model: None,
                    mode: None,
                    parts: vec![AdmittedPart::Text {
                        text: format!("prompt {order}"),
                    }],
                    display_alias: None,
                    sender_sequence: None,
                    expires_at_ms: u64::MAX,
                },
            },
        },
        queue_order: order,
        state,
        authority: QueuedAuthority {
            person_id: SENDER.parse().unwrap(),
            ticket: None,
            workspaces: Vec::new(),
        },
    }
}

fn versions(list: &WaitingList) -> Vec<(String, u32, WaitingState)> {
    list.entries()
        .into_iter()
        .map(|entry| (entry.request_id.to_string(), entry.version, entry.state))
        .collect()
}

#[test]
fn queued_prompts_wait_first_in_first_out_and_a_claim_takes_one_out() {
    let mut list = WaitingList::default();
    list.apply(SECOND, 2, &queued(2, WaitingState::Queued));
    list.apply(FIRST, 1, &queued(1, WaitingState::Queued));
    assert_eq!(
        list.entries()
            .iter()
            .map(|entry| entry.request_id.to_string())
            .collect::<Vec<_>>(),
        [FIRST, SECOND]
    );
    list.apply(
        FIRST,
        3,
        &CommandEvent::Claimed {
            turn_id: None,
            admission_id: "a".into(),
        },
    );
    assert_eq!(
        versions(&list),
        [(SECOND.to_owned(), 1, WaitingState::Queued)]
    );
}

#[test]
fn a_pause_and_a_resume_bump_only_the_entries_they_move() {
    let mut list = WaitingList::default();
    list.apply(FIRST, 1, &queued(1, WaitingState::Paused));
    list.apply(SECOND, 2, &queued(2, WaitingState::Queued));
    list.apply(
        "",
        3,
        &CommandEvent::QueuePaused {
            waiting_reason: None,
            reason: QueuePauseReason::Restart,
        },
    );
    assert_eq!(
        versions(&list),
        [
            (FIRST.to_owned(), 1, WaitingState::Paused),
            (SECOND.to_owned(), 2, WaitingState::Paused),
        ]
    );
    list.apply(
        "019f0000-0000-7000-8000-000000000199",
        4,
        &CommandEvent::EntryChanged {
            target_request_id: FIRST.parse().unwrap(),
            change: WaitingEntryChange::Released,
        },
    );
    assert_eq!(
        versions(&list),
        [
            (FIRST.to_owned(), 2, WaitingState::Queued),
            (SECOND.to_owned(), 2, WaitingState::Paused),
        ],
        "send-now releases only the named entry (R66)"
    );
    list.apply(FIRST, 5, &CommandEvent::QueueResumed);
    assert_eq!(
        versions(&list),
        [
            (FIRST.to_owned(), 2, WaitingState::Queued),
            (SECOND.to_owned(), 3, WaitingState::Queued),
        ]
    );
}

#[test]
fn a_cancel_a_pull_back_a_refusal_and_a_failure_each_take_the_entry_out() {
    for (actor, event) in [
        (
            "019f0000-0000-7000-8000-000000000199",
            CommandEvent::EntryChanged {
                target_request_id: FIRST.parse().unwrap(),
                change: WaitingEntryChange::Cancelled,
            },
        ),
        (
            "019f0000-0000-7000-8000-000000000199",
            CommandEvent::EntryChanged {
                target_request_id: FIRST.parse().unwrap(),
                change: WaitingEntryChange::PulledBack,
            },
        ),
        (
            FIRST,
            CommandEvent::Refused {
                sender: SENDER.parse().unwrap(),
                content_sha256: "0".repeat(64).parse().unwrap(),
                reason: CommandRefusalCode::PermissionWithdrawn,
            },
        ),
        (
            FIRST,
            CommandEvent::Ended {
                outcome: CommandEndOutcome::FailedBeforeEffect {
                    reason: CommandRefusalCode::BodyHashMismatch,
                },
            },
        ),
    ] {
        let mut list = WaitingList::default();
        list.apply(FIRST, 1, &queued(1, WaitingState::Queued));
        list.apply(actor, 2, &event);
        assert!(list.is_empty(), "{event:?}");
    }
}
