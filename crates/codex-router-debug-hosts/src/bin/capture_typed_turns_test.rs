//! The capture's own judgement: the drained change stream, its replay onto the hub's
//! snapshots, and the exact witness comparisons, including the negative control.

use super::*;
use switchboard_session_payloads::{
    BoundedText, FileChange, FileChangeKind, FirstSeenAtMs, GroupPlace,
};

#[test]
fn claude_capture_requires_sdk_path_without_acp_launch_arguments() {
    let parse = |args: &[&str]| {
        parse_options(
            [
                "--provider",
                "claude",
                "--runtime-dir",
                "/tmp/proof",
                "--out",
                "/tmp/output",
            ]
            .into_iter()
            .chain(args.iter().copied())
            .map(String::from)
            .collect(),
        )
    };
    let options = parse(&["--claude-sdk-path", "/sdk/sdk.mjs"]).unwrap();
    let CaptureProvider::Claude(command) = options.provider else {
        panic!("expected Claude SDK")
    };
    let binding = command.claude_binding().unwrap();
    assert!(binding.launch.arguments.is_empty());
    assert_eq!(
        binding.launch.environment,
        [(
            "SWITCHBOARD_CLAUDE_SDK_PATH".to_owned(),
            "/sdk/sdk.mjs".to_owned()
        )]
    );
    assert!(parse(&["--executable", "/bin/sh"]).is_err());
    assert!(parse(&["--claude-sdk-path", "/sdk/sdk.mjs", "--argument", "acp"]).is_err());
}

fn item(id: &str, order: u64, call: ToolCall) -> Item {
    Item {
        id: id.parse().expect("item id"),
        turn: None,
        order: order.into(),
        first_seen_at_ms: FirstSeenAtMs::try_from(0_u64).expect("time"),
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group".parse().expect("group id"),
                order: 0_u64.into(),
            },
            body: AssistantBody::ToolCall {
                call: Box::new(call),
            },
        },
    }
}

fn call(kind: ToolKind, action: ToolAction, state: ToolState) -> ToolCall {
    ToolCall {
        source_name: None,
        kind,
        title: None,
        action,
        state,
        locations: Vec::new(),
        omitted_locations: None,
    }
}

fn completed(output: &str, exit_code: Option<i32>) -> ToolState {
    ToolState::Completed {
        output: Some(BoundedText::whole(output)),
        exit_code,
    }
}

fn shell(command: &str, state: ToolState) -> ToolCall {
    call(
        ToolKind::Execute,
        ToolAction::Shell {
            command: BoundedText::whole(command),
            folder: None,
        },
        state,
    )
}

fn snapshot(items: Vec<Item>) -> TypedItemsSnapshot {
    TypedItemsSnapshot {
        replay_epoch: 1,
        items,
    }
}

fn pending(id: &str, order: u64) -> Item {
    item(
        id,
        order,
        call(ToolKind::Other, ToolAction::NotReported, ToolState::Pending),
    )
}

#[test]
fn the_drained_changes_must_pass_through_the_end_snapshot() {
    // Arrange
    let first = pending("item-a", 0);
    let first_done = item("item-a", 0, shell("ls", completed("a", Some(0))));
    let second = pending("item-b", 1);
    let changes = vec![
        TypedItemChange::Placed(first),
        TypedItemChange::Updated(first_done.clone()),
        TypedItemChange::Placed(second.clone()),
        TypedItemChange::Completed(first_done.id.clone()),
    ];
    let end = snapshot(vec![first_done, second]);

    // Act
    let complete = replay_through(&snapshot(Vec::new()), &changes, &end);
    let dropped_placement = replay_through(&snapshot(Vec::new()), &changes[..2], &end);
    let reset = replay_through(
        &snapshot(Vec::new()),
        &[TypedItemChange::Reset { replay_epoch: 2 }],
        &end,
    );

    // Assert
    assert_eq!(complete.expect("the stream reaches the end snapshot"), 3);
    assert!(
        dropped_placement.is_err(),
        "a lost change never reaches the end snapshot"
    );
    assert!(reset.is_err(), "a new history number fails the capture");
}

#[test]
fn an_update_that_moves_an_item_fails_the_replay() {
    // Arrange
    let placed = pending("item-a", 0);
    let moved = item("item-b", 0, shell("ls", ToolState::Pending));

    // Act
    let replayed = replay_through(
        &snapshot(vec![placed]),
        &[TypedItemChange::Updated(moved.clone())],
        &snapshot(vec![moved]),
    );

    // Assert
    assert!(replayed.is_err());
}

#[tokio::test]
async fn the_collector_drains_every_queued_change_and_fails_on_lag_or_close() {
    // Arrange: two queued changes and the stop already sent.
    let (sender, receiver) = broadcast::channel(8);
    let (stop, stopped) = oneshot::channel();
    sender
        .send(TypedItemChange::Placed(pending("item-a", 0)))
        .expect("subscriber");
    sender
        .send(TypedItemChange::Placed(pending("item-b", 1)))
        .expect("subscriber");
    stop.send(()).expect("collector waiting");
    let (lagging_sender, lagging) = broadcast::channel(1);
    for order in 0..3 {
        lagging_sender
            .send(TypedItemChange::Placed(pending("item-a", order)))
            .expect("subscriber");
    }
    let (closing_sender, closing) = broadcast::channel::<TypedItemChange>(8);
    drop(closing_sender);

    // Act
    let drained = collect_changes(receiver, stopped).await;
    let lagged = collect_changes(lagging, oneshot::channel().1).await;
    let closed = collect_changes(closing, oneshot::channel().1).await;

    // Assert
    assert_eq!(drained.expect("a clean drain").len(), 2);
    assert!(lagged.expect_err("lag fails").contains("lagged"));
    assert!(closed.expect_err("close fails").contains("closed"));
}

#[test]
fn the_witness_checks_are_exact_and_the_control_needs_the_withheld_call() {
    // Arrange
    let scratch = tempfile::tempdir().expect("scratch");
    let scratch = scratch.path().canonicalize().expect("canonical scratch");
    std::fs::write(scratch.join(WITNESS_FILE), WITNESS_CONTENT).expect("witness file");
    let edit = call(
        ToolKind::Edit,
        ToolAction::FileChange {
            changes: vec![FileChange {
                path: BoundedText::whole(scratch.join(WITNESS_FILE).display().to_string()),
                change: FileChangeKind::Added,
                diff: Some(FileDiff::Texts {
                    old: None,
                    new: WITNESS_CONTENT.to_owned(),
                }),
            }],
            omitted_changes: None,
        },
        completed("", None),
    );
    let exact = vec![
        item(
            "item-a",
            0,
            shell(WITNESS_COMMAND, completed("typed-capture", Some(0))),
        ),
        item("item-b", 1, edit.clone()),
    ];
    let wider_command = vec![
        item(
            "item-a",
            0,
            shell(
                &format!("{WITNESS_COMMAND} && true"),
                completed("typed-capture", Some(0)),
            ),
        ),
        item("item-b", 1, edit),
    ];
    let withheld = vec![item(
        "item-a",
        0,
        call(
            ToolKind::Execute,
            ToolAction::NotReported,
            completed("typed-capture", Some(0)),
        ),
    )];

    // Act
    let positive = judge(&exact, &scratch, false);
    let near_miss = judge(&wider_command, &scratch, false);
    let control = judge(&withheld, &scratch, true);
    let control_without_the_call = judge(&[], &scratch, true);
    let control_with_a_command = judge(&exact, &scratch, true);

    // Assert
    assert_eq!(positive["passed"], json!(true), "{positive}");
    assert_eq!(near_miss["passed"], json!(false), "{near_miss}");
    assert_eq!(control["passed"], json!(true), "{control}");
    assert_eq!(control_without_the_call["passed"], json!(false));
    assert_eq!(control_with_a_command["passed"], json!(false));
}
