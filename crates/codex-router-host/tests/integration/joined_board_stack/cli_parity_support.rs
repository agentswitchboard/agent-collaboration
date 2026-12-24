//! CLI and raw MCP observations on the same served board socket.
use collaboration_client::{
    central_tool_port::{ReplyPayload, WorkspaceAnswer, WorkspaceResult},
    switchboard_workspace_ports::link_tool_result::{LinkToolOutput, LinkToolResult},
};
use collaboration_protocol::{ApiSocketPath, McpEndpoint};
use reqwest::{Client, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::Row as _;
use tokio::process::Command;

use super::stack_fixture::{JoinedBoardStack, done};

pub(super) async fn post(http: &Client, path: &str, method: &str, params: Value) -> Response {
    http.post(format!("http://localhost{path}"))
        .header("accept", "application/json, text/event-stream")
        .header("mcp-protocol-version", "2025-11-25")
        .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
        .send()
        .await
        .unwrap()
}

pub(super) async fn rpc(
    http: &Client,
    endpoint: McpEndpoint,
    method: &str,
    params: Value,
) -> Value {
    let response = post(http, endpoint.path(), method, params).await;
    assert_eq!(response.status(), StatusCode::OK, "{endpoint:?} {method}");
    let text = response.text().await.unwrap();
    let data = text
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .unwrap_or(&text);
    let reply: Value = serde_json::from_str(data).unwrap();
    assert_eq!(reply.get("id").and_then(Value::as_u64), Some(1));
    reply
}

pub(super) async fn mcp_workspace_call(
    stack: &JoinedBoardStack,
    caller: &str,
    tool: &str,
    mut args: Value,
    error: bool,
) -> Value {
    let directory = stack.api.directory();
    let socket = directory.join(ApiSocketPath::ServiceSocket.file_name());
    let http = Client::builder()
        .unix_socket(socket)
        .no_proxy()
        .build()
        .unwrap();
    let fields = args.as_object_mut().unwrap();
    fields.insert("callerSessionId".into(), json!(caller));
    fields.insert("workspaceId".into(), json!(stack.workspace));
    let params = json!({"name":tool,"arguments":args});
    let reply = rpc(&http, McpEndpoint::Workspace, "tools/call", params).await;
    let result = reply
        .get("result")
        .unwrap_or_else(|| panic!("{tool}: {reply}"));
    assert_eq!(result.get("isError").unwrap(), error, "{tool}: {reply}");
    let output = result.get("structuredContent").unwrap();
    let text = result.pointer("/content/0/text").unwrap().as_str().unwrap();
    assert_eq!(output.get("text").unwrap(), text, "{tool}");
    output.clone()
}

async fn invoke_cli(
    stack: &JoinedBoardStack,
    caller: &str,
    args: &[&str],
    code: i32,
    json: bool,
) -> String {
    let binary = std::env::var_os("AGENT_COLLABORATION_BINARY")
        .unwrap_or_else(|| panic!("set AGENT_COLLABORATION_BINARY"));
    let mut command = Command::new(binary);
    command.env_clear();
    for key in ["PATH", "HOME", "TMPDIR"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command
        .env("SWITCHBOARD_SESSION_ID", caller)
        .args(args)
        .arg("--workspace-id")
        .arg(stack.workspace.as_str())
        .arg("--service-directory")
        .arg(stack.api.directory());
    if json {
        command.arg("--json");
    }
    let out = command.output().await.unwrap();
    assert_eq!(out.status.code(), Some(code), "{args:?}: {out:?}");
    assert!(out.stderr.is_empty(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

pub(super) async fn run_board_cli(
    stack: &JoinedBoardStack,
    caller: &str,
    args: &[&str],
    code: i32,
) -> Value {
    serde_json::from_str(&invoke_cli(stack, caller, args, code, true).await).unwrap()
}

pub(super) async fn run_board_cli_plain(
    stack: &JoinedBoardStack,
    caller: &str,
    args: &[&str],
) -> String {
    invoke_cli(stack, caller, args, 0, false).await
}

pub(super) fn thread_scope_json(thread: &str) -> Value {
    json!({"kind":"thread","thread_id":thread})
}

pub(super) fn inbox_scope_json() -> Value {
    json!({"kind":"inbox"})
}

pub(super) fn decode(value: Value) -> LinkToolOutput {
    serde_json::from_value(value).unwrap()
}

pub(super) fn workspace_result(output: Value) -> WorkspaceResult {
    let LinkToolResult::Answered {
        reply: ReplyPayload::Workspace(reply),
    } = decode(output).result
    else {
        panic!("expected a Central workspace answer");
    };
    reply.result
}

pub(super) fn created(output: Value, kind: &str) -> String {
    let output = decode(output);
    let WorkspaceAnswer::Created { item, .. } = done(&output) else {
        panic!("{output:?}")
    };
    let (actual, id) = item.kind_and_id();
    assert_eq!(actual, kind);
    assert!(output.text.starts_with(&format!("Created: {kind} {id}\n")));
    id.to_owned()
}

pub(super) async fn assert_read_parity(
    stack: &JoinedBoardStack,
    caller: &str,
    args: &[&str],
    mcp: &Value,
) {
    if matches!(
        args,
        ["thread", "show", ..] | ["post", "list", ..] | ["work-trail", "show", ..]
    ) {
        let plain = run_board_cli_plain(stack, caller, args).await;
        let text = mcp.get("text").unwrap().as_str().unwrap();
        assert_eq!(plain, format!("{text}\n"));
    }
    let cli = run_board_cli(stack, caller, args, 0).await;
    assert_eq!(&cli, mcp, "{args:?}");
}

pub(super) async fn assert_refusal_parity(
    stack: &JoinedBoardStack,
    caller: &str,
    args: &[&str],
    mcp: &Value,
) {
    let cli = run_board_cli(stack, caller, args, 3).await;
    assert_eq!(&cli, mcp, "{args:?}");
}

// The reply names the first change in a batch. A mark names the change read through.
// Compare the rest of the envelope unchanged, including actor information.
pub(super) async fn assert_mirrored_write_parity(
    stack: &JoinedBoardStack,
    pair: [Value; 2],
    expected: (&str, &str),
) -> [String; 2] {
    let changes = stack
        .read_workspace_rows("SELECT position,item_kind,item_id,thread_id FROM workspace_changes")
        .await;
    let mut previous = 0;
    let mut normalized = None;
    let ids = pair.map(|mut output| {
        let typed = decode(output.clone());
        assert!(typed.result.succeeded(), "{typed:?}");
        let path = "/result/reply/reply/result/answer";
        let answer = output.pointer_mut(path).unwrap();
        let (verb, kind) = expected;
        assert_eq!(answer.get("kind").unwrap(), verb, "{kind}: {typed:?}");
        let marked = verb == "marked";
        let id_slot = if marked {
            answer.pointer_mut("/scope/thread_id").unwrap()
        } else {
            assert_eq!(answer.pointer("/item/kind").unwrap(), kind);
            answer.pointer_mut("/item/id").unwrap()
        };
        let id = id_slot.as_str().unwrap().to_owned();
        let placeholder = if marked { "<TARGET>" } else { "<ID>" };
        *id_slot = json!(placeholder);
        assert!(typed.text.contains(&id));
        let mut text = typed.text.replace(&id, placeholder);
        if verb != "unchanged" {
            let field = if marked { "through" } else { "position" };
            let slot = answer.get_mut(field).unwrap();
            let pos = slot.as_u64().unwrap();
            assert!(pos > previous);
            previous = pos;
            assert!(
                changes.iter().any(|row| {
                    row.get::<i64, _>("position") == i64::try_from(pos).unwrap()
                        && if marked {
                            row.get::<Option<String>, _>("thread_id").as_ref() == Some(&id)
                        } else {
                            row.get::<String, _>("item_kind") == kind
                                && row.get::<String, _>("item_id") == id
                        }
                }),
                "missing change {pos} for {kind} {id}"
            );
            *slot = json!("<POS>");
            let prefix = if marked { "through change" } else { "Change:" };
            assert!(text.ends_with(&format!("{prefix} {pos}")));
            text.truncate(text.len() - pos.to_string().len());
            text.push_str("<POS>");
        }
        *output.get_mut("text").unwrap() = json!(text);
        if let Some(first) = &normalized {
            assert_eq!(first, &output);
        } else {
            normalized = Some(output);
        }
        id
    });
    assert_ne!(ids[0], ids[1]);
    ids
}
