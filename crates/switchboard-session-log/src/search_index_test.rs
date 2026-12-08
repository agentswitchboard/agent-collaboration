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

#[tokio::test]
async fn the_local_owner_scope_reaches_local_only_and_granted_workspaces_but_never_another() {
    use crate::{
        SearchReadScope, SessionLogEventPayload, SessionLogGroupMember, SessionLogKey,
        SessionLogSessionInput,
        session_log_test_support::{AT_MS, event, opened_store},
    };
    let granted: workspace_ids::WorkspaceId = "01a22cbe-5137-73dd-920f-768512de55a1"
        .parse()
        .expect("workspace");
    let other: workspace_ids::WorkspaceId = "01a22e91-11fc-771b-87f1-339246386a04"
        .parse()
        .expect("workspace");
    let central: workspace_ids::CentralSessionId = "01a22cbe-5137-73dd-920f-768512de55a2"
        .parse()
        .expect("central id");
    let (_folder, mut store) = opened_store().await;
    for (name, workspace) in [
        ("local", None),
        ("granted", Some(&granted)),
        ("other", Some(&other)),
    ] {
        let key = SessionLogKey::new(name);
        store
            .ensure_session(
                &SessionLogSessionInput {
                    session_key: key.clone(),
                    agent_kind: None,
                    agent_session_id: None,
                },
                AT_MS,
            )
            .await
            .expect("session");
        if workspace.is_some() {
            store
                .bind_registration(&key, &central, workspace, AT_MS)
                .await
                .expect("bind");
        }
        let item = user_message(&format!("ask-{name}"), 1, "heron sighting");
        let events = vec![event(&store, SessionLogEventPayload::ItemFinished { item })];
        store
            .commit_group(
                &[SessionLogGroupMember::Events {
                    session_key: key,
                    events,
                }],
                AT_MS,
            )
            .await
            .expect("commit");
    }

    let mut found: Vec<String> = store
        .search(
            "heron",
            &SearchReadScope::LocalOnlyAndWorkspaces(vec![granted]),
            10,
        )
        .await
        .expect("search")
        .into_iter()
        .map(|hit| {
            assert_eq!((hit.event_number, hit.place), (1, 1));
            assert!(hit.snippet.contains("heron"), "{}", hit.snippet);
            hit.session_key
        })
        .collect();
    found.sort();

    assert_eq!(found, vec!["granted".to_owned(), "local".to_owned()]);
}

#[test]
fn query_words_are_quoted_so_no_query_text_is_read_as_fts_syntax() {
    assert_eq!(
        match_expression(r#"cargo OR "build" NEAR(x)"#),
        Some(r#""cargo" "OR" """build""" "NEAR(x)""#.to_owned())
    );
    assert_eq!(match_expression("   "), None);
}
