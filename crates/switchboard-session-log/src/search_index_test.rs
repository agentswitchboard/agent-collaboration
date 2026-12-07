use switchboard_session_payloads::{
    AssistantBody, BoundedText, FirstSeenAtMs, GroupPlace, Item, ItemBody, ItemOrder, SessionBody,
    ToolState,
};

use super::{match_expression, searchable_words};
use crate::{
    SearchSpeaker,
    session_log_test_support::{assistant_message, shell_call, user_message},
};

fn thinking(text: &str) -> Item {
    Item {
        id: "thinking-1".parse().expect("item id"),
        turn: None,
        order: ItemOrder::from(3),
        first_seen_at_ms: FirstSeenAtMs::try_from(1).expect("first seen"),
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group-1".parse().expect("group id"),
                order: ItemOrder::from(3),
            },
            body: AssistantBody::Thinking {
                text: BoundedText::whole(text),
            },
        },
    }
}

#[test]
fn the_person_the_agent_and_a_finished_tool_request_are_searchable_with_their_speaker() {
    let typed = searchable_words(&user_message("u", 1, "typed words"));
    let replied = searchable_words(&assistant_message("a", 2, "reply words"));
    let finished = searchable_words(&shell_call(
        "t",
        3,
        "cargo build",
        ToolState::Completed {
            output: Some(BoundedText::whole("compiled output words")),
            exit_code: Some(0),
        },
    ));

    assert_eq!(
        typed,
        Some((SearchSpeaker::Person, "typed words".to_owned()))
    );
    assert_eq!(
        replied,
        Some((SearchSpeaker::Agent, "reply words".to_owned()))
    );
    assert_eq!(
        finished,
        Some((SearchSpeaker::ToolRequest, "cargo build".to_owned())),
        "the command is searchable, never its output"
    );
}

#[test]
fn thinking_a_running_tool_and_router_notices_are_never_searchable() {
    let running = shell_call(
        "t",
        3,
        "cargo test",
        ToolState::Running {
            output_so_far: None,
        },
    );
    let notice = Item {
        body: ItemBody::Session {
            body: SessionBody::Notice {
                text: "notice words".to_owned(),
            },
        },
        ..user_message("n", 4, "unused")
    };

    assert_eq!(searchable_words(&thinking("private reasoning")), None);
    assert_eq!(searchable_words(&running), None);
    assert_eq!(searchable_words(&notice), None);
}

#[test]
fn query_words_are_quoted_so_no_query_text_is_read_as_fts_syntax() {
    assert_eq!(
        match_expression(r#"cargo OR "build" NEAR(x)"#),
        Some(r#""cargo" "OR" """build""" "NEAR(x)""#.to_owned())
    );
    assert_eq!(match_expression("   "), None);
}
