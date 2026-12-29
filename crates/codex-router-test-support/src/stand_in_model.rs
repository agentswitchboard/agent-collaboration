//! One server on 127.0.0.1 for three model APIs and the Router's tool servers. The model asks
//! for the planned calls, one after the other, and then ends its turn.
#![expect(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "A stand-in that cannot listen or answer must fail its test; a JSON field that is missing reads as null."
)]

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

/// The call with which a Codex model lists its tools, where Codex gives them to a script and not
/// to the model. The answer to it counts as the offer.
pub const LIST_CODEX_TOOLS: &str = r#"text(ALL_TOOLS.map((tool) => tool.name).join(" "))"#;

/// What a call to the stand-in's own tool servers gives back.
pub const TOOL_RAN: &str = "TOOL-RAN";

/// The task of a helper that Antigravity starts itself: only its offer counts, not its answers.
pub const HELPER_TASK: &str = "THE-HELPERS-TASK";

#[derive(Default)]
struct Turn {
    plan: Vec<Value>,
    /// What each call that was made gave back, in the order of the plan.
    results: Vec<String>,
    /// The Router's and other servers' tools that the newest request with any offered.
    offered: Vec<String>,
    /// The same for a helper with the task `HELPER_TASK`.
    offered_to_helper: Vec<String>,
    requests: Vec<Value>,
}

type Shared = Arc<Mutex<Turn>>;

pub struct StandInModel {
    address: SocketAddr,
    turn: Shared,
    _server: tokio_util::task::AbortOnDropHandle<()>,
}

impl StandInModel {
    pub async fn start() -> Self {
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

    #[must_use]
    pub fn origin(&self) -> String {
        format!("http://{}", self.address)
    }

    /// Starts over with these calls: `tool`, `input`, and for Codex `namespace`, or a `script`
    /// alone.
    pub fn plan(&self, plan: Vec<Value>) {
        *self.turn.lock().unwrap() = Turn {
            plan,
            ..Turn::default()
        };
    }

    /// Every request to the model since the plan was made.
    #[must_use]
    pub fn requests(&self) -> Vec<Value> {
        self.turn.lock().unwrap().requests.clone()
    }

    /// The tool servers whose tools were offered, each once and in order. Codex writes `_` for
    /// the `-` in a name.
    #[must_use]
    pub fn offered_servers(&self) -> Vec<String> {
        let servers: std::collections::BTreeSet<_> = self
            .offered()
            .iter()
            .filter_map(|name| {
                let (server, _) = name.strip_prefix("mcp__")?.split_once("__")?;
                Some(server.replace('_', "-"))
            })
            .collect();
        servers.into_iter().collect()
    }

    /// The names of the offered tools, as often as each was offered in one request.
    #[must_use]
    pub fn offered(&self) -> Vec<String> {
        self.turn.lock().unwrap().offered.clone()
    }

    /// The names of the tools that a helper with the task [`HELPER_TASK`] was offered.
    #[must_use]
    pub fn offered_to_helper(&self) -> Vec<String> {
        self.turn.lock().unwrap().offered_to_helper.clone()
    }

    /// What each call that was made gave back, in the order of the plan.
    #[must_use]
    pub fn results(&self) -> Vec<String> {
        self.turn.lock().unwrap().results.clone()
    }
}

/// Adds each tool below `value` that comes from a tool server. Codex names some of them in the
/// input of a request, and it groups a server's tools under one name.
fn add_server_tools(value: &Value, offered: &mut Vec<String>) {
    match value {
        Value::Array(items) => items
            .iter()
            .for_each(|item| add_server_tools(item, offered)),
        Value::Object(object) => {
            let name = object.get("name").and_then(Value::as_str);
            if let Some(name) = name.filter(|name| name.starts_with("mcp__")) {
                if let Some(tools) = object.get("tools").and_then(Value::as_array) {
                    let names = tools.iter().filter_map(|tool| tool["name"].as_str());
                    offered.extend(names.map(|tool| format!("{name}__{tool}")));
                } else {
                    offered.push(name.to_owned());
                }
                return;
            }
            object
                .values()
                .for_each(|item| add_server_tools(item, offered));
        }
        _ => {}
    }
}

impl Turn {
    fn receive(&mut self, request: &Value) {
        self.requests.push(request.clone());
        let mut offered = Vec::new();
        add_server_tools(&request["tools"], &mut offered);
        for item in list(request, "input").filter(|item| !item["tools"].is_null()) {
            add_server_tools(item, &mut offered);
        }
        for item in list(request, "input").filter(|item| item["type"] == "custom_tool_call_output")
        {
            let listed = item["output"].to_string();
            let words = listed.split(|sign: char| !sign.is_ascii_alphanumeric() && sign != '_');
            offered.extend(
                words
                    .filter(|word| word.starts_with("mcp__"))
                    .map(str::to_owned),
            );
        }
        if !offered.is_empty() {
            self.offered = offered;
        }
    }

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
    if path.starts_with("/mcp/") || path == "/the-persons-own" {
        tool_server(&body)
    } else if path.ends_with("/v1/messages") {
        turn.receive(&body);
        anthropic(&mut turn, &body)
    } else if path.ends_with("/responses") {
        turn.receive(&body);
        openai(&mut turn, &body)
    } else if path.contains(":generateContent") || path.contains(":streamGenerateContent") {
        gemini(&mut turn, &body, path.contains(":stream"))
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
        Some(call) if call["script"].is_string() => {
            json!({"type": "custom_tool_call", "id": format!("ctc_{id}"), "call_id": id,
                "namespace": "functions", "name": "exec", "input": call["script"]})
        }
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

/// The tools that Antigravity describes in its instructions, below the name of their server.
fn antigravity_server_tools(request: &Value) -> Vec<String> {
    let instructions: String = list(&request["systemInstruction"], "parts")
        .filter_map(|part| part["text"].as_str())
        .collect();
    let described = instructions
        .rsplit_once("<mcp_servers>")
        .and_then(|(_, rest)| Some(rest.split_once("</mcp_servers>")?.0))
        .unwrap_or_default();
    let mut server = None;
    let mut tools = Vec::new();
    for line in described.lines() {
        if let Some(name) = line.strip_prefix("# ") {
            server = Some(name);
        } else if let Some(server) = server
            && !line.is_empty()
            && !line.contains([' ', ':', '`', '<'])
        {
            tools.push(format!("mcp__{server}__{line}"));
        }
    }
    tools
}

/// The name under which `server` is offered now: Antigravity adds eight signs to the name of a server
/// that a session brings a second time.
fn name_now(server: &str, offered: &[String]) -> String {
    let offered = offered
        .iter()
        .filter_map(|tool| Some(tool.strip_prefix("mcp__")?.split_once("__")?.0));
    let mut same = offered.filter(|name| {
        let signs = name.strip_prefix(server);
        signs.is_some_and(|signs| signs.is_empty() || signs.len() == 9 && signs.starts_with('_'))
    });
    same.next().unwrap_or(server).to_owned()
}

fn gemini(turn: &mut Turn, request: &Value, is_stream: bool) -> Response {
    let contents: Vec<&Value> = list(request, "contents").collect();
    let says = |content: &Value, words: &str| {
        list(content, "parts").any(|part| {
            part["text"]
                .as_str()
                .is_some_and(|text| text.contains(words))
        })
    };
    let has_tools = list(request, "tools").next().is_some();
    let is_helper = contents
        .first()
        .is_some_and(|content| says(content, HELPER_TASK));
    let call = if is_helper {
        turn.offered_to_helper = antigravity_server_tools(request);
        None
    } else if has_tools {
        turn.requests.push(request.clone());
        turn.offered = antigravity_server_tools(request);
        // The chat goes on after a turn; the results of this one follow its prompt.
        let prompt = contents
            .iter()
            .rposition(|content| says(content, "<USER_REQUEST>"));
        let results = contents[prompt.unwrap_or_default()..]
            .iter()
            .flat_map(|content| list(content, "parts"))
            .filter(|part| !part["functionResponse"].is_null())
            .collect();
        turn.next_call(results, true)
    } else {
        None
    };
    let part = call.map_or_else(
        || json!({"text": "done"}),
        |mut call| {
            if let Some(server) = call["input"]["ServerName"].as_str() {
                call["input"]["ServerName"] = json!(name_now(server, &turn.offered));
            }
            json!({"functionCall": {"name": call["tool"], "args": call["input"]}})
        },
    );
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
