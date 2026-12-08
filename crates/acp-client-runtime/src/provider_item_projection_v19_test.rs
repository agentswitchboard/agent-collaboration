//! V19 through the real ACP projection: built-to-size ACP messages come out cut, marked
//! with their full size, and fit the item limit inside the largest envelope the hub can
//! stamp around them (256-byte ids, the largest orders and first-seen time). The hub's own
//! stamping and last guard are proved in `switchboard-session-events` (V19 at the hub).

use serde_json::json;
use session_event_model::{DraftItemBody, TypedItemFact};
use switchboard_session_payloads::{
    AssistantBody, FileDiff, FirstSeenAtMs, GroupPlace, Item, ItemBody, ItemOrder, ToolAction,
    ToolState,
};

use super::{latest_tool, observe, projection};
use crate::item_size_bounds::{
    CHANGE_LIST_BUDGET, COMMAND_CAP, DIFF_BUDGET, MESSAGE_TEXT_HEAD, MESSAGE_TEXT_TAIL, PATH_CAP,
    SHORT_FIELD_CAP, STAMPED_ENVELOPE_HEADROOM, TITLE_CAP,
};

const KIB: usize = 1024;
/// D22: an item is at most 384 KiB encoded.
const ITEM_LIMIT_BYTES: usize = 384 * KIB;

fn encoded(text: &str) -> usize {
    serde_json::to_string(text).expect("encode").len() - 2
}

/// The body inside the largest envelope the hub stamps.
fn stamped_at_largest(body: DraftItemBody) -> Item {
    let longest_id = "i".repeat(256);
    let largest_order = ItemOrder::from(u64::MAX);
    Item {
        id: longest_id.parse().expect("item id"),
        turn: Some(longest_id.parse().expect("turn id")),
        order: largest_order,
        first_seen_at_ms: FirstSeenAtMs::try_from(FirstSeenAtMs::MAX).expect("time"),
        body: match body {
            DraftItemBody::User(body) => ItemBody::User { body },
            DraftItemBody::Session(body) => ItemBody::Session { body },
            DraftItemBody::Assistant(body) => ItemBody::Assistant {
                group: GroupPlace {
                    id: longest_id.parse().expect("group id"),
                    order: largest_order,
                },
                body,
            },
        },
    }
}

fn fits(body: DraftItemBody) -> Item {
    let item = stamped_at_largest(body);
    let bytes = serde_json::to_vec(&item).expect("encode").len();
    assert!(bytes <= ITEM_LIMIT_BYTES, "stamped item is {bytes} bytes");
    item
}

fn latest_body(sink: &super::RecordingSink) -> DraftItemBody {
    sink.typed
        .lock()
        .expect("typed")
        .iter()
        .rev()
        .find_map(|fact| match fact {
            TypedItemFact::Drafted { body, .. } => Some(body.clone()),
            TypedItemFact::Completed { .. } => None,
        })
        .expect("a drafted body")
}

#[test]
fn the_stamped_envelope_fits_its_headroom() {
    let empty = stamped_at_largest(DraftItemBody::Assistant(AssistantBody::Message {
        text: switchboard_session_payloads::BoundedText::whole(""),
    }));
    let bytes = serde_json::to_vec(&empty).expect("encode").len();
    assert!(
        bytes <= STAMPED_ENVELOPE_HEADROOM,
        "envelope is {bytes} bytes"
    );
}

/// A 400 KiB reply, streamed in chunks heavy in escapes, keeps its first 256 KiB and last
/// 64 KiB (encoded), marked cut with the full size, and fits. A build that hands the reply
/// out whole fails the size assertion.
#[test]
fn a_400_kib_streamed_reply_is_cut_to_its_ends_and_fits() {
    // Arrange
    let (mut projection, sink) = projection();
    let chunk = "\"é\\".repeat(10 * KIB / 4);
    // Over 400 KiB of UTF-8 text, which encodes to half again as much.
    let chunks = 400 * KIB / chunk.len() + 1;

    // Act
    for index in 0..chunks {
        let text = if index == 0 {
            format!("START{chunk}")
        } else if index + 1 == chunks {
            format!("{chunk}END")
        } else {
            chunk.clone()
        };
        observe(
            &mut projection,
            json!({"sessionUpdate": "agent_message_chunk", "messageId": "reply",
                   "content": {"type": "text", "text": text}}),
        );
    }

    // Assert
    let body = latest_body(&sink);
    let DraftItemBody::Assistant(AssistantBody::Message { text }) = &body else {
        panic!("expected the reply, got {body:?}");
    };
    assert!(text.is_cut());
    assert!(text.text().starts_with("START") && text.text().ends_with("END"));
    assert!(encoded(text.text()) <= MESSAGE_TEXT_HEAD + MESSAGE_TEXT_TAIL);
    assert!(text.full_bytes().expect("full size").get() > (400 * KIB) as u64);
    fits(body);
}

/// A shell command printing ten times the output limit keeps its first and last parts,
/// marked cut with the full size, and fits.
#[test]
fn ten_times_the_output_limit_is_cut_and_fits() {
    // Arrange
    let (mut projection, sink) = projection();
    let output = format!("BEGIN{}FINISH", "line \"x\"\n".repeat(640 * KIB / 10));
    observe(
        &mut projection,
        json!({"sessionUpdate": "tool_call", "toolCallId": "bash", "title": "Run",
               "kind": "execute", "status": "pending", "rawInput": {"command": "yes"}}),
    );

    // Act
    observe(
        &mut projection,
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "bash", "status": "completed",
               "content": [{"type": "content", "content": {"type": "text", "text": output}}]}),
    );

    // Assert
    let call = latest_tool(&sink, "bash");
    let ToolState::Completed {
        output: Some(kept), ..
    } = &call.state
    else {
        panic!("expected completed output, got {:?}", call.state);
    };
    assert!(kept.is_cut());
    assert!(kept.text().starts_with("BEGIN") && kept.text().ends_with("FINISH"));
    assert_eq!(
        kept.full_bytes().map(|bytes| bytes.get()),
        Some(output.len() as u64)
    );
    assert!(encoded(kept.text()) <= 64 * KIB);
    fits(latest_body(&sink));
}

/// A Cursor edit touching five files whose diffs exceed the diff budget: files in the
/// agent's order, early diffs whole, the rest keep their size, all five listed, and the
/// item fits. A build that budgets each file separately comes out over the limit.
#[test]
fn a_five_file_edit_shares_one_diff_budget_and_fits() {
    // Arrange
    let (mut projection, sink) = projection();
    let content = (0..5)
        .map(|index| {
            json!({"type": "diff", "path": format!("/repo/src/file_{index}.rs"),
                   "oldText": "old\n", "newText": format!("{index}{}", "+x\n".repeat(20 * KIB))})
        })
        .collect::<Vec<_>>();

    // Act
    observe(
        &mut projection,
        json!({"sessionUpdate": "tool_call", "toolCallId": "edit", "title": "Edit five",
               "kind": "edit", "status": "completed", "content": content}),
    );

    // Assert
    let call = latest_tool(&sink, "edit");
    let ToolAction::FileChange {
        changes,
        omitted_changes: None,
    } = &call.action
    else {
        panic!("expected all five files listed, got {:?}", call.action);
    };
    let paths = changes
        .iter()
        .map(|change| change.path.text())
        .collect::<Vec<_>>();
    assert_eq!(
        paths,
        (0..5)
            .map(|index| format!("/repo/src/file_{index}.rs"))
            .collect::<Vec<_>>()
    );
    assert!(matches!(changes[0].diff, Some(FileDiff::Texts { .. })));
    assert!(matches!(changes[4].diff, Some(FileDiff::Cut { .. })));
    fits(latest_body(&sink));
}

/// An edit touching 1,024 files with long paths, then the turn's end, then a late
/// status-only update: the item lists the leading files that fit, in the agent's order,
/// each path cut to its cap with its full size, and counts every other file. What the
/// record keeps and what each update sends stay within the change list and diff budgets,
/// however many files the agent sent. A build that keeps every reported file fails on the
/// count and on the sizes.
#[test]
fn a_thousand_long_path_edit_lists_what_fits_and_counts_the_rest() {
    // Arrange
    const FILES: usize = 1024;
    let (mut projection, sink) = projection();
    let path = |index: usize| format!("/repo/{index:04}/{}", "d".repeat(5 * KIB));
    let content = (0..FILES)
        .map(|index| {
            json!({"type": "diff", "path": path(index),
                   "oldText": "old\n", "newText": format!("new {index}\n")})
        })
        .collect::<Vec<_>>();
    let sent_bytes = (0..FILES).map(|index| path(index).len()).sum::<usize>();

    // Act
    observe(
        &mut projection,
        json!({"sessionUpdate": "tool_call", "toolCallId": "edit", "title": "Edit many",
               "kind": "edit", "status": "in_progress", "content": content}),
    );
    let during_turn = latest_tool(&sink, "edit").action;
    projection.finish().expect("the turn ends");
    observe(
        &mut projection,
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "edit", "status": "completed"}),
    );

    // Assert: the late update shows the same files as the update that sent them.
    let call = latest_tool(&sink, "edit");
    assert!(matches!(call.state, ToolState::Completed { .. }));
    assert_eq!(call.action, during_turn);
    let ToolAction::FileChange {
        changes,
        omitted_changes: Some(omitted),
    } = &call.action
    else {
        panic!("expected a counted file change, got a different action");
    };
    // Assert: a leading run of files listed in order, each path cut with its size.
    assert!(!changes.is_empty() && changes.len() < FILES);
    assert_eq!(omitted.get(), (FILES - changes.len()) as u64);
    for (index, change) in changes.iter().enumerate() {
        let full = path(index);
        assert!(change.path.is_cut() && full.starts_with(change.path.text()));
        assert!(encoded(change.path.text()) <= PATH_CAP);
        assert_eq!(
            change.path.full_bytes().map(|bytes| bytes.get()),
            Some(full.len() as u64)
        );
    }
    // Assert: what is sent and what is kept stay within the list and diff budgets.
    let sent_list = serde_json::to_vec(changes).expect("encode").len();
    assert!(
        sent_list <= CHANGE_LIST_BUDGET + DIFF_BUDGET,
        "the item lists {sent_list} bytes of files"
    );
    let retained = projection.retained_tool_bytes();
    assert!(
        retained <= CHANGE_LIST_BUDGET + DIFF_BUDGET,
        "the record holds {retained} bytes of the {sent_bytes} the agent sent"
    );
    fits(latest_body(&sink));
}

/// A long title, name, command and folder, and more file locations than the metadata
/// budget holds: each cut to its cap and marked with its full size or count, measured
/// encoded.
#[test]
fn title_command_and_locations_are_cut_to_their_caps() {
    // Arrange
    let (mut projection, sink) = projection();
    let title = "T\"".repeat(KIB);
    let name = "n".repeat(3 * KIB);
    let command = format!("echo {}", "\\n".repeat(10 * KIB));
    let folder = format!("/{}", "f".repeat(6 * KIB));
    let deep = format!("/{}", "d".repeat(5 * KIB));
    let locations = std::iter::once(json!({"path": deep, "line": 1}))
        .chain((0..200).map(|index| json!({"path": format!("/repo/{index}/{}", "p".repeat(900))})))
        .collect::<Vec<_>>();

    // Act
    observe(
        &mut projection,
        json!({"sessionUpdate": "tool_call", "toolCallId": "t", "title": title, "name": name,
               "kind": "execute", "status": "pending",
               "rawInput": {"command": command, "cwd": folder},
               "locations": locations}),
    );

    // Assert
    let call = latest_tool(&sink, "t");
    let kept_title = call.title.as_ref().expect("title");
    assert!(kept_title.is_cut() && encoded(kept_title.text()) <= TITLE_CAP);
    assert_eq!(
        kept_title.full_bytes().map(|bytes| bytes.get()),
        Some(title.len() as u64)
    );
    let kept_name = call.source_name.as_ref().expect("name");
    assert!(kept_name.is_cut() && encoded(kept_name.text()) <= SHORT_FIELD_CAP);
    assert_eq!(
        kept_name.full_bytes().map(|bytes| bytes.get()),
        Some(name.len() as u64)
    );
    let ToolAction::Shell {
        command: kept,
        folder: Some(kept_folder),
    } = &call.action
    else {
        panic!(
            "expected a shell command in its folder, got {:?}",
            call.action
        );
    };
    assert!(kept.is_cut() && encoded(kept.text()) <= COMMAND_CAP);
    assert!(kept_folder.is_cut() && encoded(kept_folder.text()) <= PATH_CAP);
    assert_eq!(
        kept_folder.full_bytes().map(|bytes| bytes.get()),
        Some(folder.len() as u64)
    );
    assert!(call.locations[0].path.is_cut());
    assert!(encoded(call.locations[0].path.text()) <= PATH_CAP);
    let omitted = call.omitted_locations.expect("and N more").get();
    assert_eq!(omitted + call.locations.len() as u64, 201);
    fits(latest_body(&sink));
}
