//! V19 at the hub: items whose parts are at their D22/D47 caps still fit the item limit
//! once the hub stamps id, turn, place, group and first-seen time; an item still over the
//! limit becomes a notice at its place. The ACP projection's own cuts are proved in
//! `acp-client-runtime` (`provider_item_projection_v19_test`), measured inside the same
//! worst-case stamped envelope.

#![expect(
    clippy::expect_used,
    reason = "A built-to-size case that cannot be encoded or cut must fail its test."
)]

use session_event_model::{DraftItemBody, ItemFamily, SessionEvent};
use switchboard_session_events::{ITEM_LIMIT_BYTES, owner_inbox::HubPublicationFact};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, DecimalCount, FileChange, FileChangeKind, FileDiff, FileLocation,
    Item, ItemBody, PlanEntry, PlanEntryState, SessionBody, ToolAction, ToolCall, ToolKind,
    ToolState,
};

use crate::hub_stand::{HubStand, drafted, handle, named};

const KIB: usize = 1024;

/// Text whose JSON encoding is at most `encoded_cap` bytes, heavy in escapes and
/// multibyte characters so the encoded size is far from the character count.
fn escape_heavy_text(encoded_cap: usize) -> String {
    let unit = "\"\\é\u{1}a";
    let unit_encoded = serde_json::to_string(unit).expect("encode").len() - 2;
    unit.repeat((encoded_cap - 2) / unit_encoded)
}

fn encoded_len(item: &Item) -> usize {
    serde_json::to_vec(item).expect("encode item").len()
}

fn cut(text: String, full_bytes: u64) -> BoundedText {
    BoundedText::cut(text, DecimalCount::from(full_bytes)).expect("cut text")
}

fn turn_started() -> HubPublicationFact {
    HubPublicationFact::Event(SessionEvent::TurnStarted {
        turn_id: uuid::Uuid::now_v7().to_string(),
        input_id: session_event_model::InputId::generate(),
    })
}

/// The bytes a listed file adds to the change list apart from its kept diff text, with
/// the comma that separates it from the next.
fn listed_bytes(change: &FileChange) -> usize {
    let kept_diff = match &change.diff {
        Some(FileDiff::Texts { new, .. }) => serde_json::to_string(new).expect("encode").len() - 2,
        _ => 0,
    };
    serde_json::to_vec(change).expect("encode").len() + 1 - kept_diff
}

/// A file change at every cap: five files whose diffs are kept whole in the agent's order
/// while they fit 192 KiB together, the rest cut to their size, then files with paths cut
/// at 4 KiB while the list fits its 64 KiB, the remainder counted; output at 64 KiB; name
/// and title at 1 KiB; locations at 4 KiB each, with the remainder counted.
fn tool_at_its_caps() -> DraftItemBody {
    // Each diff encodes to just under 64 KiB ("\n" takes two bytes), so three fill the
    // 192 KiB diff budget, measured encoded as the projection measures it.
    let diff_text = |index: usize| format!("{index}{}", "+line\n".repeat((64 * KIB - 1) / 7));
    let encoded_text = |text: &str| serde_json::to_string(text).expect("encode").len() - 2;
    let mut changes = (0..5)
        .map(|index| {
            let new = diff_text(index);
            let kept_so_far = index * encoded_text(&new);
            FileChange {
                path: BoundedText::whole(format!("src/file_{index}.rs")),
                change: FileChangeKind::Changed,
                diff: Some(if kept_so_far + encoded_text(&new) <= 192 * KIB {
                    FileDiff::Texts { old: None, new }
                } else {
                    FileDiff::Cut {
                        bytes: DecimalCount::from(u64::try_from(new.len()).expect("size")),
                    }
                }),
            }
        })
        .collect::<Vec<_>>();
    let mut list_used = changes.iter().map(listed_bytes).sum::<usize>();
    for index in 0.. {
        let long = FileChange {
            path: cut(format!("{index}{}", "d/".repeat(2 * KIB - 1)), 9_000),
            change: FileChangeKind::Added,
            diff: Some(FileDiff::Cut {
                bytes: DecimalCount::from(70_000),
            }),
        };
        if list_used + listed_bytes(&long) > 64 * KIB {
            break;
        }
        list_used += listed_bytes(&long);
        changes.push(long);
    }
    DraftItemBody::Assistant(AssistantBody::ToolCall {
        call: Box::new(ToolCall {
            source_name: Some(cut(escape_heavy_text(KIB), 4 * KIB as u64)),
            kind: ToolKind::Edit,
            title: Some(cut(escape_heavy_text(KIB), 4 * KIB as u64)),
            action: ToolAction::FileChange {
                changes,
                omitted_changes: Some(DecimalCount::from(1_000)),
            },
            state: ToolState::Completed {
                output: Some(cut(escape_heavy_text(64 * KIB), 640 * KIB as u64)),
                exit_code: Some(0),
            },
            locations: (0..14)
                .map(|index| FileLocation {
                    path: cut(format!("{index}{}", "d/".repeat(2 * KIB - 1)), 9_000),
                    line: Some(1),
                })
                .collect(),
            omitted_locations: Some(DecimalCount::from(37)),
        }),
    })
}

#[tokio::test]
async fn items_at_their_caps_fit_once_stamped() {
    // Arrange: a 320 KiB (encoded) cut reply and a five-file change at every cap.
    let mut stand = HubStand::start().await;
    let reply = cut(escape_heavy_text(320 * KIB), 400 * KIB as u64);

    // Act
    stand
        .commit(vec![
            turn_started(),
            drafted(
                named(ItemFamily::AgentMessage, "reply"),
                DraftItemBody::Assistant(AssistantBody::Message {
                    text: reply.clone(),
                }),
            ),
            drafted(named(ItemFamily::ToolCall, "edit"), tool_at_its_caps()),
        ])
        .await;

    // Assert: both are kept as themselves (not notices) and each encodes within the limit.
    let snapshot = stand.typed().await;
    let [message, tool] = snapshot.items.as_slice() else {
        panic!("expected two items, got {:?}", snapshot.items);
    };
    assert!(matches!(
        &message.body,
        ItemBody::Assistant { body: AssistantBody::Message { text }, .. } if *text == reply
    ));
    let ItemBody::Assistant {
        body: AssistantBody::ToolCall { call },
        ..
    } = &tool.body
    else {
        panic!("expected the tool call, got {:?}", tool.body);
    };
    let ToolAction::FileChange {
        changes,
        omitted_changes: Some(omitted),
    } = &call.action
    else {
        panic!("expected the counted file change");
    };
    assert!(changes.len() > 5, "the list is filled to its budget");
    assert_eq!(omitted.get(), 1_000);
    assert!(matches!(changes[4].diff, Some(FileDiff::Cut { .. })));
    for item in [message, tool] {
        assert!(
            encoded_len(item) <= ITEM_LIMIT_BYTES,
            "{} bytes",
            encoded_len(item)
        );
    }
}

#[tokio::test]
async fn an_item_over_the_limit_after_every_cut_is_a_notice_at_its_place() {
    // Arrange: plan text has no part cap; 520 KiB of it cannot fit.
    let mut stand = HubStand::start().await;
    let plan = AssistantBody::Plan {
        entries: (0..65)
            .map(|index| PlanEntry {
                text: format!("{index}{}", "p".repeat(8 * KIB)),
                state: PlanEntryState::InProgress,
                priority: None,
            })
            .collect(),
    };
    stand
        .commit(vec![
            turn_started(),
            drafted(
                handle(ItemFamily::Plan, 0),
                DraftItemBody::Assistant(plan.clone()),
            ),
            drafted(
                named(ItemFamily::AgentMessage, "after"),
                DraftItemBody::Assistant(AssistantBody::Message {
                    text: BoundedText::whole("done"),
                }),
            ),
        ])
        .await;

    // Act
    let snapshot = stand.typed().await;

    // Assert: the plan is not dropped; it is a notice with its kind and size, at its place.
    let [notice, message] = snapshot.items.as_slice() else {
        panic!("expected two items, got {:?}", snapshot.items);
    };
    let ItemBody::Session {
        body:
            SessionBody::OversizedNotice {
                original_kind,
                full_bytes,
            },
    } = &notice.body
    else {
        panic!("expected the oversized notice, got {:?}", notice.body);
    };
    // The full size is the exact encoding of the item the notice replaced: the same id,
    // turn, place and first-seen time, the plan in the group the next message joined
    // (a plan is not a tool call, so the message stays in its group).
    let ItemBody::Assistant { group, .. } = &message.body else {
        panic!("expected the message, got {:?}", message.body);
    };
    let replaced = Item {
        body: ItemBody::Assistant {
            group: group.clone(),
            body: plan,
        },
        ..notice.clone()
    };
    let replaced_bytes = u64::try_from(encoded_len(&replaced)).expect("size");
    assert_eq!(original_kind, "plan");
    assert!(
        replaced_bytes > ITEM_LIMIT_BYTES as u64,
        "the case is over the limit"
    );
    assert_eq!(full_bytes.get(), replaced_bytes);
    assert!(notice.order < message.order);
    assert!(encoded_len(notice) <= ITEM_LIMIT_BYTES);
}

/// The wrong build that hands out a 400 KiB reply whole: the hub never emits it over the
/// limit, and what comes out is a notice, not the reply, so a test of the cut text fails.
#[tokio::test]
async fn an_uncut_400_kib_reply_never_leaves_the_hub_whole() {
    // Arrange
    let mut stand = HubStand::start().await;
    let whole = BoundedText::whole("r".repeat(400 * KIB));

    // Act
    stand
        .commit(vec![drafted(
            named(ItemFamily::AgentMessage, "big"),
            DraftItemBody::Assistant(AssistantBody::Message { text: whole }),
        )])
        .await;

    // Assert
    let snapshot = stand.typed().await;
    let [item] = snapshot.items.as_slice() else {
        panic!("expected one item");
    };
    assert!(encoded_len(item) <= ITEM_LIMIT_BYTES);
    assert!(matches!(
        &item.body,
        ItemBody::Session { body: SessionBody::OversizedNotice { original_kind, .. } }
            if original_kind == "message"
    ));
}
