//! DEL-04. Run the same journey on MCP alone and with the compiled CLI as first writer.
use collaboration_client::{
    central_tool_port::{
        ChangeEvent, ItemRef, ItemView, LinkRefusal, MessageCallerRefusal, RefusalReason,
        ReplyPayload, RequestStatus, WorkspaceAnswer, WorkspaceResult,
    },
    switchboard_workspace_ports::link_tool_result::{LinkToolOutput, LinkToolResult},
};
use runtime_primitives::SyncTime;
use serde_json::{Value, json};
use workspace_model::{MemberRole, WorkLogStanding};

use super::cli_parity_support::{
    assert_mirrored_write_parity, assert_read_parity, assert_refusal_parity, created, decode,
    inbox_scope_json, mcp_workspace_call, run_board_cli, thread_scope_json, workspace_result,
};
use super::del05_board_writes_cli_mcp_parity_case::rows;
use super::stack_fixture::{
    AUTHOR, JoinedBoardStack, NEIGHBOUR, done, page_bodies, request, status,
};

const MCP: u8 = 0x2a;
const COMPILED: u8 = 0x2b;
const BODY: &str = "Neighbour joined via CLI";

#[tokio::test]
async fn del04_joined_create_join_post_and_tagged_work_log_over_served_workspace_mcp() {
    journey(MCP).await;
}

#[tokio::test]
#[ignore = "runs the compiled CLI: `cargo build -p agent-collaboration`, then set AGENT_COLLABORATION_BINARY=target/debug/agent-collaboration and run with --run-ignored only"]
async fn del04_compiled_cli_and_served_mcp_parity_against_real_central() {
    journey(COMPILED).await;
}

struct Board {
    stack: JoinedBoardStack,
    case: u8,
}

impl Board {
    async fn read(&self, caller: &str, args: &[&str], tool: &str, params: Value) -> LinkToolOutput {
        let mcp = mcp_workspace_call(&self.stack, caller, tool, params, false).await;
        if self.case == COMPILED {
            assert_read_parity(&self.stack, caller, args, &mcp).await;
        }
        decode(mcp)
    }

    async fn first(
        &self,
        caller: &str,
        index: u8,
        args: &[&str],
        tool: &str,
        params: Value,
    ) -> Value {
        if self.case == COMPILED {
            let id = request(self.case, index);
            let args = [args, &["--request-id", id.as_str()]].concat();
            return run_board_cli(&self.stack, caller, &args, 0).await;
        }
        self.raw(caller, index, tool, params).await
    }

    async fn raw(&self, caller: &str, index: u8, tool: &str, mut params: Value) -> Value {
        let fields = params.as_object_mut().unwrap();
        fields.insert("requestId".into(), json!(request(self.case, index)));
        mcp_workspace_call(&self.stack, caller, tool, params, false).await
    }

    async fn post(&mut self, index: u8, thread: &str, body: &str) -> u64 {
        let args = ["thread", "post", thread, "--body", body];
        let params = json!({"threadId":thread,"body":body});
        let sent = self
            .first(NEIGHBOUR, index, &args, "thread_post", params)
            .await;
        let LinkToolResult::InOutbox {
            request_id,
            flush_at,
        } = decode(sent).result
        else {
            panic!("missing receipt")
        };
        assert_eq!(request_id, request(self.case, index));
        let mark = SyncTime::from_unix_millis(flush_at.timestamp_millis());
        assert_eq!(
            self.stack.flush_until_answered(mark).await.answered.len(),
            1
        );
        let args = ["request", "status", request_id.as_str()];
        let params = json!({"requestId":request_id});
        let result = self.read(NEIGHBOUR, &args, "request_status", params).await;
        let RequestStatus::Answered {
            reply: ReplyPayload::Workspace(reply),
        } = status(&result)
        else {
            panic!("{result:?}")
        };
        let WorkspaceResult::Done(WorkspaceAnswer::Created {
            item: ItemRef::Post(id),
            position,
        }) = &reply.result
        else {
            panic!("{reply:?}")
        };
        assert!(result.text.contains(id.as_str()));
        position.get()
    }

    async fn inbox(&self, thread: Option<&str>, mut expected: &[(u64, ChangeEvent)], mark: u64) {
        let mut after = None;
        loop {
            let mut args = vec!["inbox", "fetch", "--limit", "2"];
            if let Some(id) = thread {
                args.extend(["--thread-id", id]);
            }
            let cursor;
            if let Some(pos) = after {
                cursor = format!("{pos}");
                args.extend(["--after", &cursor]);
            }
            let params = json!({"limit":2,"threadId":thread,"after":after});
            let page = self.read(NEIGHBOUR, &args, "inbox_fetch", params).await;
            let WorkspaceAnswer::Inbox {
                entries,
                next_after_position,
                read_through,
            } = done(&page)
            else {
                panic!("{page:?}")
            };
            assert_eq!(read_through.get(), mark);
            let (current, rest) = expected.split_at(expected.len().min(2));
            let actual = entries
                .iter()
                .map(|e| (e.position.get(), e.change.event.clone()))
                .collect::<Vec<_>>();
            assert_eq!(actual, current);
            after = next_after_position.map(|p| p.get());
            assert_eq!(after, (!rest.is_empty()).then(|| current.last().unwrap().0));
            if rest.is_empty() {
                break;
            }
            expected = rest;
        }
    }
}

async fn journey(case: u8) {
    let mut board = Board {
        stack: JoinedBoardStack::start(case).await,
        case,
    };
    let args = ["area", "list", "--order", "oldest-first", "--limit", "20"];
    let params = json!({"cursor":{"order":"oldestFirst"},"limit":20});
    let areas = board.read(AUTHOR, &args, "area_list", params).await;
    let WorkspaceAnswer::Page { items, .. } = done(&areas) else {
        panic!("{areas:?}")
    };
    let [ItemView::Area(area)] = items.as_slice() else {
        panic!("{items:?}")
    };
    assert_eq!(area.name.as_str(), "Releases");
    let area = area.area_id.as_str();
    let create = |title: &str| json!({"areaId":area,"title":title,"body":"Opening"});
    let mut create_args = vec!["thread", "create", "--area-id", area];
    create_args.extend(["--title", "First", "--body", "Opening"]);
    let first = board
        .first(AUTHOR, 10, &create_args, "thread_create", create("First"))
        .await;
    let second = board
        .raw(AUTHOR, 11, "thread_create", create("Second"))
        .await;
    let threads =
        assert_mirrored_write_parity(&board.stack, [first, second], ("created", "thread")).await;
    let [a, b] = &threads;
    let join = |thread: &str| json!({"threadId":thread,"role":"participant"});
    let first = board
        .first(
            NEIGHBOUR,
            13,
            &["thread", "join", a, "--role", "participant"],
            "thread_join",
            join(a),
        )
        .await;
    let second = board.raw(NEIGHBOUR, 14, "thread_join", join(b)).await;
    assert_eq!(
        assert_mirrored_write_parity(&board.stack, [first, second], ("updated", "thread")).await,
        threads
    );
    let p1 = board.post(15, a, BODY).await;
    let p2 = board.post(16, b, BODY).await;
    for thread in &threads {
        let args = ["thread", "show", thread];
        let params = json!({"threadId":thread});
        let shown = board.read(NEIGHBOUR, &args, "thread_show", params).await;
        assert!(
            matches!(done(&shown),WorkspaceAnswer::Item{item:ItemView::Thread{thread:t,me:Some(me),..}}
            if t.thread_id.as_str()==thread && me.role==MemberRole::Participant)
        );
        let mut args = vec!["post", "list", "--thread-id", thread];
        args.extend(["--order", "oldest-first", "--limit", "20"]);
        let params = json!({"scope":{"kind":"thread","threadId":thread},
            "cursor":{"order":"oldestFirst"},"limit":20});
        let posts = board.read(NEIGHBOUR, &args, "post_list", params).await;
        assert_eq!(page_bodies(&posts), ["Opening", BODY]);
        assert!(posts.text.contains(BODY));
    }
    check_inbox(&mut board, a, b, p1, p2).await;
    check_log(&board, area).await;
    board.stack.close().await;
}

async fn check_inbox(board: &mut Board, a: &str, b: &str, p1: u64, p2: u64) {
    let query = "SELECT json_array(t.thread_id,t.title,m.actor_identity_id,m.member_role,p.body,p.created_position)
        FROM workspace_threads t JOIN workspace_thread_members m USING(thread_id)
        JOIN workspace_posts p ON p.thread_id=t.thread_id AND p.author=m.actor_identity_id
        WHERE m.left_at IS NULL AND m.actor_identity_id<>t.creator ORDER BY p.created_position";
    let stored = rows(&board.stack, query).await;
    let actor = stored.first().unwrap().get(2).unwrap().as_str().unwrap();
    assert_eq!(
        stored,
        [
            json!([a, "First", actor, "participant", BODY, p1]),
            json!([b, "Second", actor, "participant", BODY, p2])
        ]
    );
    let joined = ChangeEvent::Joined {
        member: actor.parse().unwrap(),
    };
    let created = ChangeEvent::Created;
    let posted = ChangeEvent::Posted;
    // The two opening posts each immediately follow their thread. Joins precede both flushes.
    let start = p1 - 6;
    assert_eq!(p2, p1 + 1);
    let one = [
        (start, created.clone()),
        (start + 1, posted.clone()),
        (start + 4, joined.clone()),
        (p1, posted.clone()),
    ];
    let two = [
        (start + 2, created),
        (start + 3, posted.clone()),
        (start + 5, joined),
        (p2, posted.clone()),
    ];
    let mut all = [one.clone(), two.clone()].concat();
    all.sort_by_key(|e| e.0);
    board.inbox(None, &all, 0).await;
    board.inbox(Some(a), &one, 0).await;
    let through = p1.to_string();
    let mut args = vec!["inbox", "acknowledge", "--thread-id", a];
    args.extend(["--through", &through]);
    let params = json!({"scope":thread_scope_json(a),"through":p1});
    let first = board
        .first(NEIGHBOUR, 17, &args, "inbox_acknowledge", params)
        .await;
    board.inbox(Some(a), &[], p1).await;
    board.inbox(None, &two, 0).await;
    let params = json!({"scope":thread_scope_json(b),"through":p2});
    let second = board.raw(NEIGHBOUR, 19, "inbox_acknowledge", params).await;
    assert_eq!(
        assert_mirrored_write_parity(&board.stack, [first, second], ("marked", "thread")).await,
        [a, b]
    );
    board.inbox(Some(b), &[], p2).await;
    board.inbox(None, &[], 0).await;
    let newer = board.post(21, a, "Newer").await;
    assert!(newer > p2);
    let latest = [(newer, posted)];
    board.inbox(Some(a), &latest, p1).await;
    board.inbox(None, &latest, 0).await;
    let params = json!({"scope":inbox_scope_json(),"through":newer});
    let ack = board.raw(NEIGHBOUR, 22, "inbox_acknowledge", params).await;
    assert!(
        matches!(done(&decode(ack)),WorkspaceAnswer::Marked{scope:workspace_model::ReadScope::Inbox,through} if through.get()==newer)
    );
    board.inbox(None, &[], newer).await;
    board.inbox(Some(a), &[], newer).await;
}

async fn project_page(board: &Board, area: &str) -> LinkToolOutput {
    let args = [
        "project",
        "list",
        "--area-id",
        area,
        "--order",
        "oldest-first",
        "--limit",
        "20",
    ];
    let params = json!({"areaId":area,"cursor":{"order":"oldestFirst"},"limit":20});
    let unknown = "board-unknown";
    let refused =
        mcp_workspace_call(&board.stack, unknown, "project_list", params.clone(), true).await;
    if board.case == COMPILED {
        assert_refusal_parity(&board.stack, unknown, &args, &refused).await;
    }
    assert_eq!(
        decode(refused).result,
        LinkToolResult::Refused {
            code: LinkRefusal::Caller {
                reason: MessageCallerRefusal::UnknownSession
            }
        }
    );
    board.read(AUTHOR, &args, "project_list", params).await
}

async fn check_log(board: &Board, area: &str) {
    let empty_area = created(
        board
            .raw(
                AUTHOR,
                29,
                "area_create",
                json!({"name":"Planning","description":"No projects yet"}),
            )
            .await,
        "area",
    );
    let empty = project_page(board, &empty_area).await;
    assert!(
        matches!(done(&empty), WorkspaceAnswer::Page { items, next_cursor: None } if items.is_empty())
    );
    let projects = project_page(board, area).await;
    let WorkspaceAnswer::Page {
        items,
        next_cursor: None,
    } = done(&projects)
    else {
        panic!("{projects:?}")
    };
    let [ItemView::Project(row)] = items.as_slice() else {
        panic!("{items:?}")
    };
    assert_eq!(row.area_id.as_str(), area);
    assert_eq!(row.title.as_str(), "Release 0.2");
    let project = row.project_id.as_str();
    let tool = "work_trail_add";
    let setup = json!({"projectId":project,"title":"Build"});
    let delivery = created(
        board.raw(AUTHOR, 30, "deliverable_create", setup).await,
        "deliverable",
    );
    let body = "Ship compiled parity";
    let mut decision = vec!["work-trail", "add", project, "--category", "decision-agent"];
    decision.extend(["--tag", "decision", "--tag", "release-0.2"]);
    decision.extend(["--deliverable-id", &delivery, "--body", body]);
    let draft = json!({"projectId":project,"category":"decisionAgent","body":body,
        "tags":["decision","release-0.2"],"deliverableId":delivery});
    let e1 = created(
        board.first(AUTHOR, 31, &decision, tool, draft).await,
        "workLogEntry",
    );
    let follow_up = json!({"projectId":project,"category":"log","tags":["release-0.2"],
        "body":"Follow-up log","supersedes":e1});
    let e2 = created(board.raw(AUTHOR, 32, tool, follow_up).await, "workLogEntry");
    let log = json!({"projectId":project,"body":"Untagged","category":"log","tags":[]});
    let mut args = vec!["work-trail", "add", project, "--category", "log"];
    args.extend(["--body", "Untagged"]);
    let first = board.first(AUTHOR, 33, &args, tool, log.clone()).await;
    let second = board.raw(AUTHOR, 34, tool, log.clone()).await;
    let [e3, e4] =
        assert_mirrored_write_parity(&board.stack, [first, second], ("created", "workLogEntry"))
            .await;

    let owner = RefusalReason::OwnerDecisionNeedsPerson;
    let repeated = RefusalReason::WorkLogEntryAlreadySuperseded {
        entry_id: e1.parse().unwrap(),
    };
    for (index, category, wire, reason) in [
        (35, "decision-owner", "decisionOwner", owner),
        (37, "log", "log", repeated),
    ] {
        let mut params = json!({"projectId":project,"body":"Untagged","tags":[],
            "category":wire,"requestId":request(board.case,index)});
        let id = request(board.case, index + 1);
        let mut cli = vec!["work-trail", "add", project, "--category", category];
        cli.extend(["--body", "Untagged", "--request-id", id.as_str()]);
        if wire == "log" {
            params
                .as_object_mut()
                .unwrap()
                .insert("supersedes".into(), json!(e1));
            cli.extend(["--supersedes", &e1]);
        }
        let refused = mcp_workspace_call(&board.stack, AUTHOR, tool, params, true).await;
        if board.case == COMPILED {
            assert_refusal_parity(&board.stack, AUTHOR, &cli, &refused).await;
        }
        assert_eq!(workspace_result(refused), WorkspaceResult::Refused(reason));
    }
    let invalid = json!({"projectId":project,"body":"Untagged","category":"log",
        "tags":[""],"requestId":request(board.case,39)});
    let refused = mcp_workspace_call(&board.stack, AUTHOR, tool, invalid, true).await;
    assert_eq!(
        decode(refused).result,
        LinkToolResult::Refused {
            code: LinkRefusal::InvalidArguments
        }
    );
    if board.case == COMPILED {
        let invalid_id = request(board.case, 40);
        let cli = [
            args.as_slice(),
            &["--tag", "", "--request-id", invalid_id.as_str()],
        ];
        let error = run_board_cli(&board.stack, AUTHOR, &cli.concat(), 2).await;
        assert_eq!(error.get("kind").unwrap(), "error");
        assert_eq!(error.pointer("/error/kind").unwrap(), "invalidField");
    }

    for (tags, expected) in [
        (vec![], vec![&e1, &e2, &e3, &e4]),
        (vec!["decision"], vec![&e1]),
        (vec!["decision", "release-0.2"], vec![&e1]),
        (vec!["release-0.2"], vec![&e1, &e2]),
    ] {
        let mut args = vec!["work-trail", "show", project];
        args.extend(["--order", "oldest-first", "--limit", "20"]);
        for tag in &tags {
            args.extend(["--tag", tag]);
        }
        let params =
            json!({"projectId":project,"tags":tags,"cursor":{"order":"oldestFirst"},"limit":20});
        let page = board.read(AUTHOR, &args, "work_trail_show", params).await;
        let WorkspaceAnswer::Page {
            items,
            next_cursor: None,
        } = done(&page)
        else {
            panic!("{page:?}")
        };
        assert_eq!(items.len(), expected.len());
        for (item, id) in items.iter().zip(expected) {
            let ItemView::WorkLogEntry(entry) = item else {
                panic!("{item:?}")
            };
            assert_eq!(entry.entry_id.as_str(), id);
            let standing = if id == &e1 {
                WorkLogStanding::Superseded {
                    by: e2.parse().unwrap(),
                }
            } else {
                WorkLogStanding::Current {}
            };
            assert_eq!(entry.standing, standing);
        }
    }
    let entries = rows(
        &board.stack,
        "SELECT json_array(entry_id,category,status,superseded_by_entry_id,deliverable_id,body,project_id)
        FROM workspace_work_log_entries ORDER BY created_position",
    )
    .await;
    assert_eq!(
        entries,
        [
            json!([
                e1,
                "decisionAgent",
                "superseded",
                e2,
                delivery,
                body,
                project
            ]),
            json!([e2, "log", "current", null, null, "Follow-up log", project]),
            json!([e3, "log", "current", null, null, "Untagged", project]),
            json!([e4, "log", "current", null, null, "Untagged", project])
        ]
    );
    let tags = rows(
        &board.stack,
        "SELECT json_array(t.entry_id,t.tag) FROM workspace_work_log_tags t
        JOIN workspace_work_log_entries USING(entry_id) ORDER BY created_position,tag",
    )
    .await;
    assert_eq!(
        tags,
        [
            json!([e1, "decision"]),
            json!([e1, "release-0.2"]),
            json!([e2, "release-0.2"])
        ]
    );
}
