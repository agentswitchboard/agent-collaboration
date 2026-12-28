//! Project real ACP updates into the scripted Host while the prompt stays open.
use super::*;
use crate::session_owner_scripted_harness_test::acp_replay::AcpTurns;
use acp_client_runtime::acp_projection_fixture::AcpProjectionFixture;
use serde_json::{Value, json};
use switchboard_session_events::{
    ApprovalWaitRecord, LiveTextAddition, LiveTextRefusal, SessionLiveChange, session_log_input,
    session_log_key,
};
use switchboard_session_log::{SessionLogEventPayload as Event, WaitCloseState};
use switchboard_session_payloads::{
    AssistantBody, FileDiff, Item, ItemBody, ToolAction, ToolCall, ToolState,
};

fn running(id: &str) -> Value {
    json!({"sessionUpdate":"tool_call","toolCallId":id,"title":id,
        "kind":"execute","status":"in_progress","rawInput":{"command":"pwd"},"rawOutput":"partial"})
}

fn completed(id: &str) -> Value {
    json!({"sessionUpdate":"tool_call_update","toolCallId":id,
        "status":"completed","rawOutput":"result"})
}

fn tool(item: &Item) -> &ToolCall {
    let ItemBody::Assistant {
        body: AssistantBody::ToolCall { call },
        ..
    } = &item.body
    else {
        panic!("expected a tool call: {item:?}")
    };
    call
}

fn has_result(item: &Item, expected: &str) -> bool {
    matches!(&tool(item).state, ToolState::Completed { output: Some(output), .. } if output.text() == expected)
}

struct ToolTurn {
    session: ScriptedSession,
    input: OwnerInput,
    terminal: oneshot::Receiver<OwnedSettlement>,
    projection: AcpProjectionFixture,
    log: Arc<SessionLogWriter>,
    key: SessionLogKey,
}

impl ToolTurn {
    async fn start() -> Self {
        let (mut session, log, _) = load_with_session_log(ScriptControls {
            work: ScriptedWork::HoldPromptReply,
            ..Default::default()
        })
        .await;
        let owner = session.owner();
        let mut live = attach_after_load(&session).await;
        let (input, caller) = session.start_watcher_turn(&owner).await;
        assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
        session
            .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
            .await;
        while !matches!(live.next_event().await, SessionEvent::TurnStarted { .. }) {}
        let key = session_log_key(&ProviderIdentity::session_to_board(&session.target).unwrap());
        Self {
            session,
            input,
            terminal: caller.terminal,
            projection: AcpProjectionFixture::new(
                SCRIPTED_SESSION,
                Arc::new(acp_provider_adapters::StandardAcpBehavior),
            ),
            log,
            key,
        }
    }

    async fn send(&mut self, update: Value) {
        self.projection.observe(&update).unwrap();
        self.flush().await;
        script::assert_pending(&mut self.terminal);
    }

    async fn flush(&self) {
        let owner = self.session.owner();
        let incarnation = owner.snapshots().borrow().owner.incarnation;
        let events = self.session.script.run_events(incarnation).unwrap();
        let facts = self
            .projection
            .take_live(self.input.generation, Some(self.input.turn));
        for fact in facts {
            events.send(fact).await.unwrap();
        }
        mailbox_barrier(&owner, &self.input).await;
        wait_for_settled_publications(&owner).await;
        assert_eq!(owner.save_status_for_test(), Default::default());
    }

    async fn records(&self) -> Vec<Event> {
        self.log
            .durable_cut(&self.key, 0)
            .await
            .unwrap()
            .unwrap()
            .events
            .into_iter()
            .map(|row| row.record.payload)
            .collect()
    }

    async fn finish(mut self) -> ScriptedSession {
        self.projection.finish_turn().unwrap();
        self.flush().await;
        let owner = self.session.owner();
        let incarnation = owner.snapshots().borrow().owner.incarnation;
        self.session.script.finish_prompt(incarnation).unwrap();
        script::assert_prompt_end(&self.input, self.terminal.await.unwrap());
        wait_for_settled_publications(&owner).await;
        self.session.door.shutdown().await;
        assert_eq!(owner.save_status_for_test(), Default::default());
        self.session
    }
}

const CHILD_ROOT: &str = "ROUTER_TOOL_RESULT_CHILD_ROOT";
const CHECKPOINT: &str = "tool updates settled with prompt open";

async fn checkpoint(root: &std::path::Path) -> ToolTurn {
    let mut turn = ToolTurn::start().await;
    turn.send(running("done")).await;
    turn.send(terminal("busy")).await;
    let mut first_output = shell_description("busy", "pwd -P");
    first_output["status"] = json!("in_progress");
    first_output["rawOutput"] = json!("partial");
    turn.send(first_output).await;
    turn.send(completed("done")).await;
    let path = turn
        .session
        .fixture
        .path
        .with_file_name(switchboard_session_events::SESSION_LOG_FILE_NAME);
    std::fs::write(
        root.join("restart.json"),
        serde_json::to_vec(&(path, &turn.session.target)).unwrap(),
    )
    .unwrap();
    turn
}

#[tokio::test]
async fn a_kill_keeps_the_result_and_interrupts_only_the_running_call() {
    use std::io::Write;
    use tokio::io::{AsyncBufReadExt, BufReader};

    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        let root = PathBuf::from(root);
        let _open_turn = within_steps(2_000_000, "tool checkpoint", checkpoint(&root)).await;
        println!("{CHECKPOINT}");
        std::io::stdout().flush().unwrap();
        std::future::pending::<()>().await;
    }

    let root = tempfile::tempdir().unwrap();
    let module = module_path!().split_once("::").unwrap().1;
    let selector =
        format!("{module}::a_kill_keeps_the_result_and_interrupts_only_the_running_call");
    let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &selector, "--nocapture"])
        .env(CHILD_ROOT, root.path())
        .env("TMPDIR", root.path())
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    loop {
        let line = lines
            .next_line()
            .await
            .unwrap()
            .expect("child exited before the tool checkpoint");
        if line.ends_with(CHECKPOINT) {
            break;
        }
    }
    child.kill().await.unwrap();

    let (path, target): (PathBuf, SessionRef) =
        serde_json::from_slice(&std::fs::read(root.path().join("restart.json")).unwrap()).unwrap();
    assert!(
        path.canonicalize()
            .unwrap()
            .starts_with(root.path().canonicalize().unwrap())
    );
    let key = session_log_key(&ProviderIdentity::session_to_board(&target).unwrap());
    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let writer = SessionLogWriter::open_running_for_test(&path, clock)
        .await
        .unwrap();
    let cut = writer.durable_cut(&key, 0).await.unwrap().unwrap();
    let records: Vec<_> = cut.events.iter().map(|row| &row.record.payload).collect();
    let [
        Event::TurnStarted { turn_id },
        Event::ItemOpened { item: first },
        Event::ItemOpened { item: second },
        Event::ItemOpened { item: described },
        Event::ItemFinished { item: saved },
        Event::ItemInterrupted { item: interrupted },
        Event::TurnInterrupted { turn_id: lost },
    ] = records.as_slice()
    else {
        panic!("only the running tool should be interrupted: {records:?}")
    };
    assert_eq!(turn_id, lost);
    assert_ne!(first.id, second.id);
    assert_eq!(first.id, saved.id);
    assert_eq!(second.id, described.id);
    assert_eq!(second.id, interrupted.id);
    assert_eq!(tool(second).title.as_ref().unwrap().text(), "Terminal");
    assert_eq!(tool(described).title.as_ref().unwrap().text(), "pwd -P");
    assert_eq!(tool(interrupted).action, tool(described).action);
    assert_eq!(tool(interrupted).title, tool(described).title);
    assert!(has_result(saved, "result"));
    assert!(matches!(tool(interrupted).state, ToolState::Running { .. }));
}

fn edit(status: Option<&str>, new: &str) -> Value {
    let mut note = json!({"sessionUpdate":"tool_call_update","toolCallId":"edit",
        "content":[{"type":"diff","path":"/repo/file","oldText":"old","newText":new}]});
    if let Some(status) = status {
        note["status"] = json!(status);
    }
    note
}

fn assert_diff(item: &Item, expected: &str) {
    assert!(matches!(tool(item).state, ToolState::Completed { .. }));
    let ToolAction::FileChange { changes, .. } = &tool(item).action else {
        panic!("expected a diff")
    };
    let [change] = changes.as_slice() else {
        panic!("expected one file")
    };
    assert!(
        matches!(&change.diff, Some(FileDiff::Texts { old:Some(old), new }) if old == "old" && new == expected)
    );
}

#[tokio::test]
async fn a_late_diff_is_saved_once_as_a_correction() {
    within_steps(2_000_000, "corrected diff", async {
        let mut turn = ToolTurn::start().await;
        turn.send(json!({
            "sessionUpdate": "tool_call", "toolCallId": "edit",
            "title": "Edit", "kind": "edit", "status": "pending"
        }))
        .await;
        turn.send(edit(Some("completed"), "first")).await;
        turn.send(edit(None, "last")).await;
        let changed = turn.records().await;
        let [
            Event::TurnStarted { .. },
            Event::ItemOpened { item: opened },
            Event::ItemFinished { item: finished },
            Event::ItemCorrected { item: corrected },
        ] = changed.as_slice()
        else {
            panic!("missing correction: {changed:?}")
        };
        assert_eq!(opened.id, finished.id);
        assert_eq!(finished.id, corrected.id);
        assert_diff(finished, "first");
        assert_diff(corrected, "last");
        turn.send(edit(None, "last")).await;
        assert_eq!(turn.records().await, changed);
        turn.finish().await;
    })
    .await;
}

#[tokio::test]
async fn late_running_output_is_saved_as_a_correction_and_never_reopens_live_text() {
    within_steps(2_000_000, "late tool output", async {
        let mut turn = ToolTurn::start().await;
        turn.send(running("shell")).await;
        let mut live = turn
            .log
            .capture_head_and_subscribe(&turn.key)
            .await
            .unwrap()
            .unwrap();
        let [part] = live.open_parts.as_slice() else {
            panic!("expected running output")
        };
        assert_eq!(part.text, "partial");
        turn.send(completed("shell")).await;
        turn.send(json!({
            "sessionUpdate": "tool_call_update", "toolCallId": "shell",
            "status": "in_progress", "rawOutput": "result plus late output"
        }))
        .await;
        let records = turn.records().await;
        let [
            Event::TurnStarted { .. },
            Event::ItemOpened { .. },
            Event::ItemFinished { item },
            Event::ItemCorrected { item: corrected },
        ] = records.as_slice()
        else {
            panic!("expected a finished tool and a correction: {records:?}")
        };
        assert_eq!(part.item_id, item.id);
        assert_eq!(item.id, corrected.id);
        assert!(has_result(item, "result") && has_result(corrected, "result plus late output"));
        assert!(matches!(
            live.changes.try_recv(),
            Ok(SessionLiveChange::Saved(event)) if event.record.payload == records[2]
        ));
        assert!(matches!(
            live.changes.try_recv(),
            Ok(SessionLiveChange::PartClosed { item_id, part_id })
                if item_id == item.id && part_id == part.part_id
        ));
        assert!(matches!(
            live.changes.try_recv(),
            Ok(SessionLiveChange::Saved(event)) if event.record.payload == records[3]
        ));
        assert!(matches!(
            live.changes.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
        assert_eq!(
            turn.log.append_live_text(
                &turn.key,
                LiveTextAddition {
                    item_id: part.item_id.clone(),
                    part_id: part.part_id.clone(),
                    part_revision: part.part_revision,
                    from_byte: u32::try_from(part.text.len()).unwrap(),
                    text: "late".into(),
                }
            ),
            Err(LiveTextRefusal::ItemFinished)
        );
        turn.finish().await;
    })
    .await;
}

#[tokio::test]
async fn an_approval_wait_can_close_on_either_side_of_the_saved_result() {
    within_steps(2_000_000, "approval and result", async {
        for close_first in [true, false] {
            let mut turn = ToolTurn::start().await;
            turn.send(running("permission")).await;
            let before = turn.records().await;
            let [Event::TurnStarted { turn_id }, Event::ItemOpened { item }] = before.as_slice()
            else {
                panic!("missing approval target: {before:?}")
            };
            assert_eq!(item.turn.as_ref(), Some(turn_id));
            let wait = ApprovalWaitRecord {
                private_ref: Uuid::now_v7().to_string(),
                turn_id: item.turn.clone(),
                item_id: Some(item.id.clone()),
            };
            let board = ProviderIdentity::session_to_board(&turn.session.target).unwrap();
            turn.log
                .force_wait_open(
                    session_log_input(&board),
                    wait.clone(),
                    Uuid::now_v7().to_string(),
                )
                .await
                .unwrap();
            if close_first {
                turn.log.record_wait_closed(wait.clone()).await.unwrap();
            }
            turn.send(completed("permission")).await;
            if !close_first {
                turn.log.record_wait_closed(wait.clone()).await.unwrap();
            }
            let records = turn.records().await;
            let [_, _, opened, third, fourth] = records.as_slice() else {
                panic!("missing wait or result: {records:?}")
            };
            let (closed, finished) = if close_first {
                (third, fourth)
            } else {
                (fourth, third)
            };
            assert_eq!(
                *opened,
                Event::ApprovalWaitOpened {
                    private_ref: wait.private_ref.clone(),
                    turn_id: wait.turn_id.clone(),
                    item_id: wait.item_id.clone(),
                }
            );
            assert_eq!(
                *closed,
                Event::ApprovalWaitClosed {
                    private_ref: wait.private_ref,
                    turn_id: wait.turn_id,
                    item_id: wait.item_id,
                    local_state: WaitCloseState::Closed,
                }
            );
            assert!(matches!(
                finished, Event::ItemFinished { item: saved }
                    if saved.id == item.id && has_result(saved, "result")
            ));
            turn.finish().await;
        }
    })
    .await;
}

#[tokio::test]
async fn loading_the_same_completed_call_again_leaves_every_log_event_unchanged() {
    within_steps(2_000_000, "tool replay", async {
        let mut turn = ToolTurn::start().await;
        let replay = vec![running("load"), completed("load")];
        for update in &replay {
            turn.send(update.clone()).await;
        }
        let log = turn.log.clone();
        let key = turn.key.clone();
        let session = turn.finish().await;
        let before = log.durable_cut(&key, 0).await.unwrap().unwrap();
        let results: Vec<_> = before
            .events
            .iter()
            .filter_map(|row| match &row.record.payload {
                Event::ItemFinished { item } => Some(item),
                _ => None,
            })
            .collect();
        let [saved] = results.as_slice() else {
            panic!("expected exactly one saved result")
        };
        assert!(has_result(saved, "result"));
        let board = ProviderIdentity::session_to_board(&session.target).unwrap();
        let loaded = start_recorded_session(
            session.fixture,
            session.target,
            &log,
            ScriptControls {
                history: Some(Arc::new(AcpTurns {
                    replay,
                    live: Vec::new(),
                })),
                ..Default::default()
            },
        )
        .await;
        let owner = loaded.owner();
        owner.drain_events_for_test().await;
        wait_for_settled_publications(&owner).await;
        let snapshot = loaded.hub.typed_items_snapshot_live(&board).await.unwrap();
        let [replayed] = snapshot.items.as_slice() else {
            panic!(
                "the tool was not replayed exactly once: {:?}",
                snapshot.items
            )
        };
        assert!(has_result(replayed, "result"));
        assert_eq!(owner.save_status_for_test(), Default::default());
        loaded.door.shutdown().await;
        assert_eq!(log.durable_cut(&key, 0).await.unwrap().unwrap(), before);
    })
    .await;
}

fn terminal(id: &str) -> Value {
    json!({"sessionUpdate":"tool_call","toolCallId":id,"name":"Bash","title":"Terminal",
        "kind":"execute","status":"pending","rawInput":{}})
}

fn shell_description(id: &str, command: &str) -> Value {
    json!({"sessionUpdate":"tool_call_update","toolCallId":id,"title":command,
        "rawInput":{"command":command,"cwd":"/work/example"},"locations":[{"path":"/work/example/file"}]})
}

fn running_update(id: &str, output: &str) -> Value {
    json!({"sessionUpdate":"tool_call_update","toolCallId":id,"status":"in_progress","rawOutput":output})
}

#[tokio::test]
async fn claude_terminal_shows_its_command_at_approval_then_streams_once_and_records_usage() {
    within_steps(2_000_000, "running tool", check_claude_terminal()).await;
}

async fn check_claude_terminal() {
    use switchboard_session_payloads::{SessionBody, UsageAmount, UsageMetric, UsageScope};
    let mut turn = ToolTurn::start().await;
    let board = ProviderIdentity::session_to_board(&turn.session.target).unwrap();
    turn.send(terminal("shell")).await;
    turn.send(shell_description("shell", "p")).await;
    turn.send(shell_description("shell", "pw")).await;
    turn.send(shell_description("shell", "pwd")).await;
    let before = turn.records().await;
    let [
        Event::TurnStarted { turn_id },
        Event::ItemOpened { item: first },
        Event::ItemOpened { item: input },
    ] = before.as_slice()
    else {
        panic!("input streamed too many saves: {before:?}")
    };
    assert_eq!(tool(first).title.as_ref().unwrap().text(), "Terminal");
    assert_eq!(tool(input).title.as_ref().unwrap().text(), "p");
    let wait = ApprovalWaitRecord {
        private_ref: Uuid::now_v7().to_string(),
        turn_id: Some(turn_id.clone()),
        item_id: Some("shell".parse().unwrap()),
    };
    turn.log
        .force_wait_open(
            session_log_input(&board),
            wait.clone(),
            Uuid::now_v7().to_string(),
        )
        .await
        .unwrap();
    let waiting = turn.records().await;
    let [
        ..,
        Event::ItemOpened { item: described },
        Event::ApprovalWaitOpened { .. },
    ] = waiting.as_slice()
    else {
        panic!("wait missed description: {waiting:?}")
    };
    assert!(
        matches!(&tool(described).action,ToolAction::Shell{command,..} if command.text()=="pwd")
    );
    turn.log.record_wait_closed(wait).await.unwrap();
    turn.send(shell_description("shell", "pwd -P")).await;
    let mut live = turn
        .log
        .capture_head_and_subscribe(&turn.key)
        .await
        .unwrap()
        .unwrap();
    turn.send(running_update("shell", "abc")).await;
    let SessionLiveChange::Saved(event) = live.changes.try_recv().unwrap() else {
        panic!("description first")
    };
    let Event::ItemOpened { item } = event.record.payload else {
        panic!("running description")
    };
    assert_eq!(item.id, first.id);
    assert_eq!(item.order, first.order);
    assert_eq!(item.first_seen_at_ms, first.first_seen_at_ms);
    assert_eq!(item.turn, first.turn);
    assert!(matches!(
        tool(&item).state,
        ToolState::Running {
            output_so_far: None
        }
    ));
    assert_eq!(tool(&item).title.as_ref().unwrap().text(), "pwd -P");
    assert!(matches!(
        live.changes.try_recv().unwrap(),
        SessionLiveChange::PartRevision {
            part_revision: 1,
            ..
        }
    ));
    assert!(
        matches!(live.changes.try_recv().unwrap(),SessionLiveChange::TextAdded(piece) if piece.from_byte==0 && piece.text=="abc")
    );
    turn.send(shell_description("shell", "pwd -L")).await;
    turn.send(running_update("shell", "abcdef")).await;
    assert!(
        matches!(live.changes.try_recv().unwrap(),SessionLiveChange::TextAdded(piece) if piece.from_byte==3 && piece.text=="def")
    );
    assert!(matches!(
        live.changes.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    let snapshot = turn
        .session
        .hub
        .typed_items_snapshot_live(&board)
        .await
        .unwrap();
    assert_eq!(
        snapshot
            .items
            .iter()
            .filter(|entry| entry.id == item.id)
            .count(),
        1
    );

    let usage = json!({"sessionUpdate":"usage_update","used":21430,"size":1000000,"cost":{"amount":0.0014490600000000003,"currency":"USD"}});
    turn.send(usage.clone()).await;
    let used = turn.records().await;
    turn.send(usage).await;
    assert_eq!(turn.records().await, used);
    assert_eq!(
        used.iter()
            .filter(|row| matches!(row, Event::ItemOpened { .. }))
            .count(),
        4
    );
    let readings: Vec<_> = used
        .iter()
        .filter_map(|row| match row {
            Event::ItemFinished {
                item:
                    Item {
                        body:
                            ItemBody::Session {
                                body: SessionBody::Usage { reading },
                            },
                        ..
                    },
            } => Some(reading),
            _ => None,
        })
        .collect();
    assert_eq!(readings.len(), 2);
    assert_eq!(readings[0].metric, UsageMetric::ContextUsed);
    assert_eq!(readings[0].scope, UsageScope::Session);
    assert!(
        matches!(readings[0].amount,UsageAmount::Count{value,capacity:Some(capacity)} if value.get()==21430 && capacity.get()==1000000)
    );
    assert_eq!(readings[1].metric, UsageMetric::Cost);
    assert_eq!(readings[1].scope, UsageScope::Session);
    assert!(
        matches!(&readings[1].amount,UsageAmount::Money{amount,currency} if amount.as_str()=="0.0014490600000000003" && currency.as_str()=="USD")
    );
    turn.send(completed("shell")).await;
    let last = turn.records().await;
    let Some(Event::ItemFinished { item: finished }) = last.last() else {
        panic!("finished")
    };
    assert_eq!(finished.id, item.id);
    assert_eq!(tool(finished).title.as_ref().unwrap().text(), "pwd -L");
    turn.finish().await;
}

#[tokio::test]
async fn an_input_after_output_waits_for_completion_without_restarting_the_part() {
    within_steps(2_000_000, "late tool input", async {
        let mut turn = ToolTurn::start().await;
        turn.send(terminal("late")).await;
        turn.send(running_update("late","abc")).await;
        let mut live=turn.log.capture_head_and_subscribe(&turn.key).await.unwrap().unwrap();
        let [part] = live.open_parts.as_slice() else {panic!("one output part")};
        assert_eq!(part.text,"abc");
        turn.send(shell_description("late","pwd")).await;
        turn.send(running_update("late","abcdef")).await;
        assert!(matches!(live.changes.try_recv().unwrap(),SessionLiveChange::TextAdded(piece)
            if piece.item_id == part.item_id && piece.part_revision == part.part_revision && piece.from_byte==3 && piece.text=="def"));
        assert!(matches!(live.changes.try_recv(),Err(tokio::sync::broadcast::error::TryRecvError::Empty)));
        turn.send(completed("late")).await;
        let events=turn.records().await;
        let [Event::TurnStarted{..},Event::ItemOpened{item:opened},Event::ItemFinished{item:finished}]=events.as_slice() else {panic!("unexpected save: {events:?}")};
        assert_eq!(opened.id,finished.id);
        assert_eq!(tool(opened).title.as_ref().unwrap().text(),"Terminal");
        assert_eq!(tool(finished).title.as_ref().unwrap().text(),"pwd");
        turn.finish().await;
    }).await;
}
