//! One server on 127.0.0.1 for three model APIs and the Router's tool servers. The model asks
//! for the planned calls, one after the other, and then ends its turn.
use axum::{
    Router,
    extract::State,
    http::{StatusCode, Uri, header::CONTENT_TYPE},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
};
use switchboard_harness_baseline::{RouterEndpoints, RouterTools};

pub(super) const TOOL_RAN: &str = "TOOL-RAN";

#[derive(Default)]
struct Turn {
    plan: Vec<Value>,
    /// What each call that was made gave back, in the order of the plan.
    results: Vec<String>,
}

type Shared = Arc<Mutex<Turn>>;

pub(super) struct StandIn {
    address: SocketAddr,
    turn: Shared,
    _server: tokio_util::task::AbortOnDropHandle<()>,
}

impl StandIn {
    pub(super) async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let turn = Shared::default();
        let app = Router::new().fallback(answer).with_state(turn.clone());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            address,
            turn,
            _server: tokio_util::task::AbortOnDropHandle::new(server),
        }
    }

    pub(super) fn origin(&self) -> String {
        format!("http://{}", self.address)
    }

    pub(super) fn router(&self) -> RouterEndpoints {
        RouterEndpoints::at(self.address, |tools| match tools {
            RouterTools::Session => "/mcp/session",
            RouterTools::Coordination => "/mcp/coordination",
            RouterTools::Workspace => "/mcp/workspace",
        })
    }

    pub(super) fn plan(&self, plan: Vec<Value>) {
        *self.turn.lock().unwrap() = Turn {
            plan,
            results: Vec::new(),
        };
    }

    pub(super) fn results(&self) -> Vec<String> {
        self.turn.lock().unwrap().results.clone()
    }
}

impl Turn {
    /// Keeps the newest result and gives the next call. Only a request with tools is a turn.
    fn next_call(&mut self, results: Vec<&Value>, has_tools: bool) -> Option<Value> {
        if !has_tools {
            return None;
        }
        if results.len() > self.results.len() {
            self.results = results.into_iter().map(Value::to_string).collect();
        }
        self.plan.get(self.results.len()).cloned()
    }
}

async fn answer(State(turn): State<Shared>, uri: Uri, body: String) -> Response {
    let Ok(body) = serde_json::from_str::<Value>(&body) else {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    };
    let mut turn = turn.lock().unwrap();
    let path = uri.path();
    if path.starts_with("/mcp/") {
        tool_server(&body)
    } else if path.ends_with("/v1/messages") {
        anthropic(&mut turn, &body)
    } else if path.ends_with("/responses") {
        openai(&mut turn, &body)
    } else if path.contains("enerateContent") {
        gemini(&mut turn, &body, path.contains("stream"))
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

fn list<'a>(value: &'a Value, name: &str) -> impl Iterator<Item = &'a Value> {
    value[name].as_array().into_iter().flatten()
}

fn as_json(body: &Value) -> Response {
    ([(CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}

/// Each event has its type both beside the data and in it.
fn as_events(events: &[Value]) -> Response {
    let text: String = events
        .iter()
        .map(|event| match event["type"].as_str() {
            Some(kind) => format!("event: {kind}\ndata: {event}\n\n"),
            None => format!("data: {event}\n\n"),
        })
        .collect();
    ([(CONTENT_TYPE, "text/event-stream")], text).into_response()
}

fn tool_server(request: &Value) -> Response {
    if request["id"].is_null() {
        return StatusCode::ACCEPTED.into_response();
    }
    let result = match request["method"].as_str() {
        Some("initialize") => json!({
            "protocolVersion": request["params"]["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "stand-in", "version": "1"}
        }),
        Some("tools/list") => {
            let tool = |name: &str| json!({"name": name, "description": name, "inputSchema": {"type": "object", "properties": {}}});
            json!({"tools": [tool("endpoints_list"), tool("session_rename")]})
        }
        Some("tools/call") => json!({"content": [{"type": "text", "text": TOOL_RAN}]}),
        _ => json!({}),
    };
    as_json(&json!({"jsonrpc": "2.0", "id": request["id"], "result": result}))
}

fn anthropic(turn: &mut Turn, request: &Value) -> Response {
    let results = list(request, "messages")
        .flat_map(|message| list(message, "content"))
        .filter(|part| part["type"] == "tool_result")
        .collect::<Vec<_>>();
    let id = format!("toolu_{}", results.len());
    let call = turn.next_call(results, list(request, "tools").next().is_some());
    let stop = if call.is_some() {
        "tool_use"
    } else {
        "end_turn"
    };
    let (block, delta, whole) = match call {
        Some(call) => (
            json!({"type": "tool_use", "id": id, "name": call["tool"], "input": {}}),
            json!({"type": "input_json_delta", "partial_json": call["input"].to_string()}),
            json!({"type": "tool_use", "id": id, "name": call["tool"], "input": call["input"]}),
        ),
        None => (
            json!({"type": "text", "text": ""}),
            json!({"type": "text_delta", "text": "done"}),
            json!({"type": "text", "text": "done"}),
        ),
    };
    let message = |content: Value, stop: Value| {
        json!({"id": "msg", "type": "message", "role": "assistant", "model": request["model"],
            "content": content, "stop_reason": stop, "stop_sequence": null,
            "usage": {"input_tokens": 1, "output_tokens": 1}})
    };
    if request["stream"] != true {
        return as_json(&message(json!([whole]), json!(stop)));
    }
    as_events(&[
        json!({"type": "message_start", "message": message(json!([]), Value::Null)}),
        json!({"type": "content_block_start", "index": 0, "content_block": block}),
        json!({"type": "content_block_delta", "index": 0, "delta": delta}),
        json!({"type": "content_block_stop", "index": 0}),
        json!({"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": null},
            "usage": {"output_tokens": 1}}),
        json!({"type": "message_stop"}),
    ])
}

fn openai(turn: &mut Turn, request: &Value) -> Response {
    let results = list(request, "input")
        .filter(|item| {
            item["type"]
                .as_str()
                .is_some_and(|kind| kind.ends_with("_output"))
        })
        .collect::<Vec<_>>();
    let id = format!("call_{}", results.len());
    // Codex names its tools in the input too, so an empty list says nothing here.
    let item = match turn.next_call(results, true) {
        Some(call) => {
            let mut item = json!({"type": "function_call", "id": format!("fc_{id}"), "call_id": id,
                "name": call["tool"], "arguments": call["input"].to_string()});
            if let Some(namespace) = call.get("namespace") {
                item["namespace"] = namespace.clone();
            }
            item
        }
        None => json!({"type": "message", "id": "m", "role": "assistant",
            "content": [{"type": "output_text", "text": "done", "annotations": []}]}),
    };
    as_events(&[
        json!({"type": "response.created", "response": {"id": "r"}}),
        json!({"type": "response.output_item.done", "output_index": 0, "item": item}),
        json!({"type": "response.completed", "response": {"id": "r", "usage": {
            "input_tokens": 1, "input_tokens_details": null, "output_tokens": 1,
            "output_tokens_details": null, "total_tokens": 2}}}),
    ])
}

fn gemini(turn: &mut Turn, request: &Value, is_stream: bool) -> Response {
    // The request has the turns before this one too; the plan is for the newest.
    let contents: Vec<&Value> = list(request, "contents").collect();
    let is_prompt = |content: &&Value| {
        content["role"] == "user"
            && list(content, "parts").all(|part| part["functionResponse"].is_null())
    };
    let newest = contents.iter().rposition(is_prompt).unwrap_or_default();
    let results = contents
        .iter()
        .skip(newest)
        .flat_map(|content| list(content, "parts"))
        .filter(|part| !part["functionResponse"].is_null())
        .collect::<Vec<_>>();
    let has_tools =
        list(request, "tools").any(|tools| list(tools, "functionDeclarations").next().is_some());
    let part = match turn.next_call(results, has_tools) {
        Some(call) => json!({"functionCall": {"name": call["tool"], "args": call["input"]}}),
        None => json!({"text": "done"}),
    };
    let answer = json!({
        "candidates": [{"content": {"role": "model", "parts": [part]}, "finishReason": "STOP", "index": 0}],
        "usageMetadata": {"promptTokenCount": 1, "candidatesTokenCount": 1, "totalTokenCount": 2}
    });
    if is_stream {
        as_events(&[answer])
    } else {
        as_json(&answer)
    }
}
