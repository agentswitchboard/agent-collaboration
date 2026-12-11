use super::{
    ItemPublishSink, PublishedKind, ReadProtocolVersion, ReadVersionError, ReadVersionTable,
    ReadVersionTableError, SessionReadAssembler, assistant_kind, session_kind, tool_action_kind,
};
use serde_json::json;
use switchboard_session_payloads::{
    AssistantBody, BoundedText, FileLocation, FirstSeenAtMs, GroupPlace, Item, ItemBody, RawInput,
    SessionBody, ToolAction, ToolCall, ToolKind, ToolState, UserBody,
};

#[derive(Default)]
struct RecordingSink {
    published: Vec<Item>,
}

impl ItemPublishSink for RecordingSink {
    fn publish(&mut self, item: Item) {
        self.published.push(item);
    }
}

const V1: ReadProtocolVersion = ReadProtocolVersion::FIRST;
const V2: ReadProtocolVersion = ReadProtocolVersion::new(2);

fn placed(id: &str, order: u64, body: ItemBody) -> Item {
    Item {
        id: id.parse().unwrap(),
        turn: Some("turn-a".parse().unwrap()),
        order: order.into(),
        first_seen_at_ms: FirstSeenAtMs::try_from(1_700_000_000_000).unwrap(),
        body,
    }
}

fn group() -> GroupPlace {
    GroupPlace {
        id: "group-a".parse().unwrap(),
        order: 3.into(),
    }
}

fn fetch_call() -> ToolCall {
    ToolCall {
        source_name: Some(BoundedText::whole("web")),
        kind: ToolKind::Fetch,
        title: Some(BoundedText::whole("Fetch notes")),
        action: ToolAction::Fetch {
            url: "https://example.invalid/notes".into(),
        },
        state: ToolState::Failed {
            output: Some(BoundedText::whole("404")),
            exit_code: Some(1),
            message: Some(BoundedText::whole("not found")),
        },
        locations: vec![FileLocation {
            path: BoundedText::whole("notes.md"),
            line: Some(2),
        }],
        omitted_locations: Some(4.into()),
    }
}

fn records() -> Vec<Item> {
    vec![
        placed(
            "user-1",
            1,
            ItemBody::User {
                body: UserBody::Message {
                    text: BoundedText::whole("go"),
                    sender: String::new(),
                    display_alias: None,
                    body_ref: None,
                },
            },
        ),
        placed(
            "thinking-1",
            2,
            ItemBody::Assistant {
                group: group(),
                body: AssistantBody::Thinking {
                    text: BoundedText::whole("plan"),
                },
            },
        ),
        placed(
            "tool-1",
            3,
            ItemBody::Assistant {
                group: group(),
                body: AssistantBody::ToolCall {
                    call: Box::new(fetch_call()),
                },
            },
        ),
        placed(
            "notice-1",
            4,
            ItemBody::Session {
                body: SessionBody::OversizedNotice {
                    original_kind: "toolCall".into(),
                    full_bytes: 524_288.into(),
                },
            },
        ),
    ]
}

// A table in which three of today's kinds are pretended to be new in version 2.
fn table_with_newer_kinds() -> ReadVersionTable {
    ReadVersionTable::new(
        V1,
        V2,
        vec![
            (PublishedKind::Assistant("thinking"), V2),
            (PublishedKind::ToolAction("fetch"), V2),
            (PublishedKind::Session("oversizedNotice"), V2),
        ],
    )
    .unwrap()
}

#[test]
fn an_unserved_version_is_refused_before_anything_is_handed_out() {
    for (table, requested) in [
        (ReadVersionTable::current(), ReadProtocolVersion::new(0)),
        (ReadVersionTable::current(), V2),
        (table_with_newer_kinds(), ReadProtocolVersion::new(99)),
    ] {
        let mut sink = RecordingSink::default();
        let result = SessionReadAssembler::new(table.clone()).assemble_items(
            requested,
            &records(),
            &mut sink,
        );
        assert!(
            matches!(
                result,
                Err(ReadVersionError::UnsupportedVersion { requested: refused, .. }) if refused == requested
            ),
            "{requested}: {result:?}"
        );
        assert!(sink.published.is_empty(), "{requested}: nothing is sent");
    }
}

#[test]
fn the_current_table_hands_out_every_item_unchanged_at_version_one() {
    let mut sink = RecordingSink::default();
    SessionReadAssembler::new(ReadVersionTable::current())
        .assemble_items(V1, &records(), &mut sink)
        .unwrap();
    assert_eq!(sink.published, records());
}

#[test]
fn a_newer_kind_falls_back_to_other_at_the_same_id_place_and_group() {
    let mut sink = RecordingSink::default();
    SessionReadAssembler::new(table_with_newer_kinds())
        .assemble_items(V1, &records(), &mut sink)
        .unwrap();
    let originals = records();
    assert_eq!(sink.published.len(), originals.len());
    for (published, original) in sink.published.iter().zip(&originals) {
        assert_eq!(published.id, original.id);
        assert_eq!(published.turn, original.turn);
        assert_eq!(published.order, original.order);
        assert_eq!(published.first_seen_at_ms, original.first_seen_at_ms);
    }
    let [user, thinking, tool, notice] = sink.published.as_slice() else {
        panic!("four items were published: {:?}", sink.published);
    };
    assert_eq!(user, &originals[0]);
    assert_eq!(
        thinking.body,
        ItemBody::Assistant {
            group: group(),
            body: AssistantBody::Other {
                source_kind: "thinking".into(),
                text: None,
            },
        }
    );
    assert_eq!(
        notice.body,
        ItemBody::Session {
            body: SessionBody::Other {
                source_kind: "oversizedNotice".into(),
                text: None,
            },
        }
    );
    let ItemBody::Assistant {
        group: tool_group,
        body: AssistantBody::ToolCall { call },
    } = &tool.body
    else {
        panic!("the tool call stays a tool call: {tool:?}");
    };
    assert_eq!(tool_group, &group());
    let expected = ToolCall {
        action: ToolAction::Other {
            input: RawInput::Value {
                value: json!({"kind": "fetch", "url": "https://example.invalid/notes"}),
            },
        },
        ..fetch_call()
    };
    assert_eq!(
        call.as_ref(),
        &expected,
        "state, output, title and locations are kept"
    );
}

#[test]
fn a_reader_at_the_newer_version_gets_the_kinds_unchanged() {
    let mut sink = RecordingSink::default();
    SessionReadAssembler::new(table_with_newer_kinds())
        .assemble_items(V2, &records(), &mut sink)
        .unwrap();
    assert_eq!(sink.published, records());
}

#[test]
fn a_table_refuses_introductions_outside_its_served_versions() {
    assert_eq!(
        ReadVersionTable::new(V2, V1, vec![]),
        Err(ReadVersionTableError::OldestAfterNewest)
    );
    let kind = PublishedKind::Session("usage");
    assert_eq!(
        ReadVersionTable::new(V1, V1, vec![(kind, V2)]),
        Err(ReadVersionTableError::IntroductionOutsideServedVersions { kind, version: V2 })
    );
}

#[test]
fn the_fallback_kind_names_are_the_published_wire_kinds() {
    let assistant = [
        AssistantBody::Message {
            text: BoundedText::whole("a"),
        },
        AssistantBody::Thinking {
            text: BoundedText::whole("a"),
        },
        AssistantBody::ToolCall {
            call: Box::new(fetch_call()),
        },
        AssistantBody::Plan { entries: vec![] },
        AssistantBody::Other {
            source_kind: "x".into(),
            text: None,
        },
    ];
    for body in &assistant {
        assert_eq!(
            serde_json::to_value(body).unwrap()["kind"],
            assistant_kind(body)
        );
    }
    let session = [
        SessionBody::Notice { text: "a".into() },
        SessionBody::SettingChange { text: "a".into() },
        SessionBody::OversizedNotice {
            original_kind: "x".into(),
            full_bytes: 1.into(),
        },
        SessionBody::Other {
            source_kind: "x".into(),
            text: None,
        },
    ];
    for body in &session {
        assert_eq!(
            serde_json::to_value(body).unwrap()["kind"],
            session_kind(body)
        );
    }
    let actions = [
        ToolAction::NotReported,
        ToolAction::Shell {
            command: BoundedText::whole("ls"),
            folder: None,
        },
        ToolAction::FileChange {
            changes: vec![],
            omitted_changes: None,
        },
        ToolAction::FileRead {
            path: "a".into(),
            lines: None,
        },
        ToolAction::Fetch { url: "u".into() },
        ToolAction::SubAgent {
            description: None,
            child: None,
        },
        ToolAction::Other {
            input: RawInput::NotReported,
        },
    ];
    for action in &actions {
        assert_eq!(
            serde_json::to_value(action).unwrap()["kind"],
            tool_action_kind(action)
        );
    }
}
