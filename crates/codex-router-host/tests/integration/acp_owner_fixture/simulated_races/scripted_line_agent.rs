//! An in-process ACP agent for scenario tests (design note §11.8): it
//! answers JSON-RPC lines on its end of a duplex pair and records every
//! method it reads, in order. It offers session/close and session/load (an
//! empty load, no replay), gives each session/new its own ID and an effort
//! setting, answers each prompt at once with end_turn, can hold its answers
//! to setting changes until the test releases them, and refuses anything
//! else as method not found. A scenario can also hold its answers to
//! session/load, have a load come back in a given mode (a select option
//! "mode": default, plan, auto), read every mode change it was sent, and
//! send its own session/request_permission for a session.

use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, WriteHalf};

pub(super) type KnownSessions = Arc<Mutex<BTreeSet<String>>>;

/// The methods the agent has read, and a signal for each new one.
#[derive(Clone, Default)]
pub(super) struct ScriptedLineAgent {
    known_sessions: Option<KnownSessions>,
    methods: Arc<Mutex<Vec<String>>>,
    changed: Arc<tokio::sync::Notify>,
    sessions: Arc<AtomicUsize>,
    hold_settings: Arc<AtomicBool>,
    settings_released: Arc<tokio::sync::Notify>,
    settings_answered: Arc<AtomicUsize>,
    offers_fast: Arc<AtomicBool>,
    fast_off_requests: Arc<AtomicUsize>,
    hold_loads: Arc<AtomicBool>,
    loads_released: Arc<tokio::sync::Notify>,
    hold_next_load: Arc<AtomicBool>,
    load_released: Arc<AtomicBool>,
    held_load_answered: Arc<AtomicBool>,
    restore_error: Arc<Mutex<Option<i32>>>,
    next_restore_replay: Arc<Mutex<Option<String>>>,
    restored_mode: Arc<Mutex<Option<String>>>,
    mode_sets: Arc<Mutex<Vec<String>>>,
    prompt_sessions: Arc<Mutex<Vec<String>>>,
    hold_next_prompt: Arc<AtomicBool>,
    held_prompt_reply: Arc<Mutex<Option<Value>>>,
    next_fault: Arc<Mutex<Option<AgentFault>>>,
    mode_reply: Arc<Mutex<Option<ModeReply>>>,
    writer: Arc<Mutex<Option<AgentWriter>>>,
    responses: Arc<Mutex<Vec<Value>>>,
}

type AgentWriter = Arc<tokio::sync::Mutex<WriteHalf<tokio::io::DuplexStream>>>;

#[derive(Clone, Copy, Debug)]
pub(super) enum WireFault {
    Exit,
    Silence,
    MalformedPromptReply,
    InvalidUtf8,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum FaultPoint {
    Prompt,
    AfterStreamingChunk,
    Cancel,
    Close,
}

#[derive(Debug)]
struct AgentFault {
    point: FaultPoint,
    effect: WireFault,
}

#[derive(Clone)]
pub(super) enum ModeReply {
    Selected(String),
    NoCatalogue,
}

impl ScriptedLineAgent {
    /// Serves `connection` until it closes.
    pub(super) fn start(
        connection: tokio::io::DuplexStream,
    ) -> (Self, tokio::task::JoinHandle<()>) {
        Self::default().spawn(connection)
    }

    pub(super) fn start_with_sessions(
        connection: tokio::io::DuplexStream,
        known_sessions: KnownSessions,
    ) -> (Self, tokio::task::JoinHandle<()>) {
        Self {
            known_sessions: Some(known_sessions),
            ..Self::default()
        }
        .spawn(connection)
    }

    fn spawn(self, connection: tokio::io::DuplexStream) -> (Self, tokio::task::JoinHandle<()>) {
        let serving = self.clone();
        let task = tokio::spawn(async move { serving.serve(connection).await });
        (self, task)
    }

    /// Every method read so far, in order.
    pub(super) fn methods(&self) -> Vec<String> {
        self.methods
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Resolves once the agent has read `method`.
    pub(super) async fn received(&self, method: &str) {
        loop {
            let changed = self.changed.notified();
            if self.methods().iter().any(|seen| seen == method) {
                return;
            }
            changed.await;
        }
    }

    /// Answers to setting changes wait until `release_setting_answers`.
    pub(super) fn hold_setting_answers(&self) {
        self.hold_settings.store(true, Ordering::SeqCst);
    }

    /// Sends every held setting answer, and answers later ones at once.
    pub(super) fn release_setting_answers(&self) {
        self.hold_settings.store(false, Ordering::SeqCst);
        self.settings_released.notify_waiters();
    }

    pub(super) async fn setting_answers_sent(&self, count: usize) {
        loop {
            let changed = self.changed.notified();
            if self.settings_answered.load(Ordering::SeqCst) >= count {
                return;
            }
            changed.await;
        }
    }

    pub(super) fn offer_fast_on_admission(&self) {
        self.offers_fast.store(true, Ordering::SeqCst);
    }

    pub(super) async fn fast_off_requests_received(&self, count: usize) {
        loop {
            let changed = self.changed.notified();
            if self.fast_off_requests.load(Ordering::SeqCst) >= count {
                return;
            }
            changed.await;
        }
    }

    /// Answers to session/load wait until `release_load_answers`.
    pub(super) fn hold_load_answers(&self) {
        self.hold_loads.store(true, Ordering::SeqCst);
    }

    /// Sends every held load answer, and answers later ones at once.
    pub(super) fn release_load_answers(&self) {
        self.hold_loads.store(false, Ordering::SeqCst);
        self.load_released.store(true, Ordering::SeqCst);
        self.loads_released.notify_waiters();
    }

    pub(super) fn release_first_load(&self) {
        self.load_released.store(true, Ordering::SeqCst);
        self.loads_released.notify_waiters();
    }

    pub(super) async fn received_loads(&self, count: usize) {
        loop {
            let changed = self.changed.notified();
            if self
                .methods()
                .iter()
                .filter(|method| *method == "session/load")
                .count()
                >= count
            {
                return;
            }
            changed.await;
        }
    }

    pub(super) fn hold_next_restore_answer(&self) {
        self.load_released.store(false, Ordering::SeqCst);
        self.hold_next_load.store(true, Ordering::SeqCst);
    }

    pub(super) fn reject_next_restore(&self, code: i32) {
        *self
            .restore_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(code);
    }

    pub(super) fn replay_on_next_restore(&self, text: &str) {
        *self
            .next_restore_replay
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(text.to_owned());
    }

    pub(super) async fn held_load_answer_sent(&self) {
        loop {
            let changed = self.changed.notified();
            if self.held_load_answered.load(Ordering::SeqCst) {
                return;
            }
            changed.await;
        }
    }

    pub(super) async fn send_replay_chunk(&self, session_id: &str, text: &str) {
        let writer = self
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .expect("the agent is serving");
        let frame = json!({"jsonrpc":"2.0","method":"session/update","params":{
            "sessionId":session_id,"update":{
                "sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}
            }
        }});
        assert!(write_line(&writer, &frame).await);
    }

    /// Every session/load comes back with the session in `mode`.
    pub(super) fn restore_in_mode(&self, mode: &str) {
        *self
            .restored_mode
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(mode.to_owned());
    }

    pub(super) fn next_mode_reply(&self, reply: ModeReply) {
        *self
            .mode_reply
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(reply);
    }

    /// Every mode value the agent was asked to switch to, in order.
    pub(super) fn mode_sets(&self) -> Vec<String> {
        self.mode_sets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(super) async fn mode_sets_received(&self, count: usize) {
        loop {
            let changed = self.changed.notified();
            if self.mode_sets().len() >= count {
                return;
            }
            changed.await;
        }
    }

    pub(super) fn prompt_sessions(&self) -> Vec<String> {
        self.prompt_sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(super) fn hold_next_prompt(&self) {
        self.hold_next_prompt.store(true, Ordering::SeqCst);
    }

    pub(super) fn fault_at(&self, point: FaultPoint, effect: WireFault) {
        let pending = self
            .next_fault
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(AgentFault { point, effect });
        assert!(pending.is_none(), "one pending wire fault");
    }

    pub(super) async fn send_uncorrelated_malformed_json(&self) -> Value {
        let writer = self
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .expect("the agent is serving");
        assert!(write_bytes(&writer, b"{not-json\n").await);
        self.wait_for_response(&Value::Null).await
    }

    fn take_fault(&self, method: &str) -> Option<AgentFault> {
        let mut fault = self
            .next_fault
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if fault.as_ref().is_some_and(|armed| match armed.point {
            FaultPoint::Prompt | FaultPoint::AfterStreamingChunk => method == "session/prompt",
            FaultPoint::Cancel => method == "session/cancel",
            FaultPoint::Close => method == "session/close",
        }) {
            fault.take()
        } else {
            None
        }
    }

    pub(super) async fn wait_for_held_prompt(&self) {
        loop {
            let changed = self.changed.notified();
            if self
                .held_prompt_reply
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some()
            {
                return;
            }
            changed.await;
        }
    }

    pub(super) async fn release_held_prompt(&self) {
        let response = self
            .held_prompt_reply
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .expect("held prompt reply");
        self.send_frame(&response).await;
    }

    pub(super) async fn announce_replay_tool(&self, session_id: &str, tool_id: &str) {
        self.send_frame(&json!({"jsonrpc":"2.0","method":"session/update","params":{
            "sessionId":session_id,"update":{"sessionUpdate":"tool_call","toolCallId":tool_id,
            "title":"Provisional tool","status":"pending"}
        }}))
        .await;
    }

    pub(super) async fn update_tool(&self, session_id: &str, tool_id: &str, title: &str) {
        self.send_frame(&json!({"jsonrpc":"2.0","method":"session/update","params":{
            "sessionId":session_id,"update":{"sessionUpdate":"tool_call_update","toolCallId":tool_id,
            "title":title,"status":"completed"}
        }}))
        .await;
    }

    pub(super) async fn send_stale_tool_callbacks(&self, tool_id: &str) {
        let todo = self.request_callback("stale-todo", "cursor/update_todos", json!({
            "toolCallId":tool_id,"todos":[{"id":"stale","content":"expired restore todo sentinel","status":"pending"}],"merge":false,
        })).await;
        assert_eq!(todo.pointer("/error/code"), Some(&json!(-32601)));
        let plan = self.request_callback("stale-plan", "cursor/create_plan", json!({
            "toolCallId":tool_id,"name":"expired restore plan sentinel","plan":"do not apply",
        })).await;
        assert_eq!(plan.pointer("/error/code"), Some(&json!(-32601)));
        let question = self.request_question("stale-question", tool_id).await;
        assert_eq!(
            question.get("result"),
            Some(&json!({"outcome":{"outcome":"cancelled"}}))
        );
    }

    pub(super) async fn request_question(&self, request_id: &str, tool_id: &str) -> Value {
        self.request_callback(
            request_id,
            "cursor/ask_question",
            json!({
                "toolCallId":tool_id, "questions":[{"id":"choice","prompt":"Proceed?",
                    "options":[{"id":"yes","label":"Yes"}]}]
            }),
        )
        .await
    }

    pub(super) async fn send_notification(&self, method: &str, params: Value) {
        self.send_frame(&json!({"jsonrpc":"2.0","method":method,"params":params}))
            .await;
    }

    async fn send_frame(&self, frame: &Value) {
        let writer = self
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .expect("the agent is serving");
        assert!(write_line(&writer, frame).await, "the client end is open");
    }

    pub(super) async fn request_callback(
        &self,
        request_id: &str,
        method: &str,
        params: Value,
    ) -> Value {
        self.send_frame(&json!({"jsonrpc":"2.0","id":request_id,"method":method,"params":params}))
            .await;
        self.wait_for_response(&json!(request_id)).await
    }

    async fn wait_for_response(&self, request_id: &Value) -> Value {
        loop {
            let changed = self.changed.notified();
            if let Some(response) = self
                .responses
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .find(|response| response.get("id") == Some(request_id))
                .cloned()
            {
                return response;
            }
            changed.await;
        }
    }

    /// Sends session/request_permission for `session_id` and answers the
    /// client's response: its result, or its error.
    pub(super) async fn request_permission(&self, session_id: &str) -> Value {
        let request_id = "agent-permission";
        let request = json!({"jsonrpc": "2.0", "id": request_id, "method": "session/request_permission", "params": {
            "sessionId": session_id,
            "toolCall": {"toolCallId": "scripted-tool", "title": "Scripted action", "kind": "edit"},
            "options": [
                {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                {"optionId": "reject", "name": "Reject", "kind": "reject_once"},
            ],
        }});
        let writer = self
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .expect("the agent is serving");
        assert!(
            write_line(&writer, &request).await,
            "the client end is open"
        );
        loop {
            let changed = self.changed.notified();
            if let Some(response) = self
                .responses
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .find(|response| response.get("id") == Some(&json!(request_id)))
                .cloned()
            {
                return response;
            }
            changed.await;
        }
    }

    async fn serve(&self, connection: tokio::io::DuplexStream) {
        let (reader, writer) = tokio::io::split(connection);
        let writer: AgentWriter = Arc::new(tokio::sync::Mutex::new(writer));
        *self.writer.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&writer));
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(frame) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let Some(method) = frame.get("method").and_then(Value::as_str) else {
                // A response to a request the agent sent.
                self.responses
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(frame);
                self.changed.notify_waiters();
                continue;
            };
            let fault = self.take_fault(method);
            self.methods
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(method.to_owned());
            self.changed.notify_waiters();
            if let Some(fault) = fault {
                if matches!(fault.point, FaultPoint::AfterStreamingChunk) {
                    let session_id = frame
                        .pointer("/params/sessionId")
                        .and_then(Value::as_str)
                        .expect("prompt session");
                    self.send_replay_chunk(session_id, "before the wire fault")
                        .await;
                }
                match fault.effect {
                    WireFault::Exit => break,
                    WireFault::Silence => continue,
                    WireFault::InvalidUtf8 => {
                        assert!(write_bytes(&writer, &[0xff, 0xfe, b'\n']).await);
                        continue;
                    }
                    WireFault::MalformedPromptReply => {
                        let held = self
                            .held_prompt_reply
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .take();
                        let prompt_id = frame
                            .get("id")
                            .or_else(|| held.as_ref()?.get("id"))
                            .expect("pending prompt request ID");
                        assert!(write_line(&writer, &json!({"jsonrpc":"2.0", "id":prompt_id, "result":{"stopReason":false}})).await);
                        continue;
                    }
                }
            }
            let Some(id) = frame.get("id") else {
                continue;
            };
            let reply = match method {
                "initialize" => json!({"jsonrpc": "2.0", "id": id, "result": {
                    "protocolVersion": 1,
                    "agentCapabilities": {"loadSession": true, "sessionCapabilities": {"close": {}, "resume": {}}},
                    "agentInfo": {"name": "scripted-line-agent", "version": "1"},
                    "authMethods":[{"id":"cursor_login","name":"Cursor login"}],
                }}),
                "authenticate" => json!({"jsonrpc":"2.0","id":id,"result":{}}),
                "cursor/list_available_models" => {
                    json!({"jsonrpc":"2.0","id":id,"result":{"models":[]}})
                }
                "session/new" => {
                    let number = self.sessions.fetch_add(1, Ordering::SeqCst) + 1;
                    let session_id = if number == 1 {
                        "scripted-session".to_owned()
                    } else {
                        format!("scripted-session-{number}")
                    };
                    if let Some(sessions) = &self.known_sessions {
                        sessions
                            .lock()
                            .expect("known sessions")
                            .insert(session_id.clone());
                    }
                    json!({"jsonrpc": "2.0", "id": id, "result": {
                        "sessionId": session_id,
                        "configOptions": if self.offers_fast.load(Ordering::SeqCst) {
                            fast_options(true)
                        } else {
                            effort_options("medium")
                        },
                    }})
                }
                "session/set_config_option"
                    if frame.pointer("/params/configId").and_then(Value::as_str)
                        == Some("mode") =>
                {
                    let value = frame
                        .pointer("/params/value")
                        .and_then(Value::as_str)
                        .unwrap_or("default")
                        .to_owned();
                    self.mode_sets
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(value.clone());
                    self.changed.notify_waiters();
                    let result = match self
                        .mode_reply
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .take()
                    {
                        Some(ModeReply::Selected(mode)) => {
                            json!({"configOptions": mode_and_effort_options(&mode)})
                        }
                        Some(ModeReply::NoCatalogue) => json!({}),
                        None => json!({"configOptions": mode_and_effort_options(&value)}),
                    };
                    json!({"jsonrpc": "2.0", "id": id, "result": result})
                }
                "session/set_config_option"
                    if frame.pointer("/params/configId").and_then(Value::as_str)
                        == Some("fast") =>
                {
                    assert_eq!(frame.pointer("/params/value"), Some(&Value::Bool(false)));
                    self.fast_off_requests.fetch_add(1, Ordering::SeqCst);
                    self.changed.notify_waiters();
                    json!({"jsonrpc": "2.0", "id": id, "result": {
                        "configOptions": fast_options(false),
                    }})
                }
                "session/set_config_option" => {
                    let value = frame
                        .pointer("/params/value")
                        .and_then(Value::as_str)
                        .unwrap_or("medium")
                        .to_owned();
                    json!({"jsonrpc": "2.0", "id": id, "result": {
                        "configOptions": effort_options(&value),
                    }})
                }
                "session/prompt" => {
                    let session_id = frame
                        .pointer("/params/sessionId")
                        .and_then(Value::as_str)
                        .expect("prompt session");
                    self.prompt_sessions
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(session_id.to_owned());
                    let reply =
                        json!({"jsonrpc": "2.0", "id": id, "result": {"stopReason": "end_turn"}});
                    if self.hold_next_prompt.swap(false, Ordering::SeqCst) {
                        *self
                            .held_prompt_reply
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner) = Some(reply);
                        self.changed.notify_waiters();
                        continue;
                    }
                    reply
                }
                "session/load"
                    if self.known_sessions.as_ref().is_some_and(|sessions| {
                        let session = frame
                            .pointer("/params/sessionId")
                            .and_then(Value::as_str)
                            .expect("load session ID");
                        !sessions.lock().expect("known sessions").contains(session)
                    }) =>
                {
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32002,"message":"unknown session"}})
                }
                "session/load" | "session/resume" => {
                    let replay = self
                        .next_restore_replay
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .take();
                    if let Some(replay) = replay {
                        let session = frame
                            .pointer("/params/sessionId")
                            .and_then(Value::as_str)
                            .expect("restore session");
                        self.send_replay_chunk(session, &replay).await;
                    }
                    let restored = self
                        .restored_mode
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clone();
                    let error = self
                        .restore_error
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .take();
                    let reply = if let Some(code) = error {
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":"scripted restore failure"}})
                    } else {
                        match restored {
                            Some(mode) => json!({"jsonrpc": "2.0", "id": id, "result": {
                                "configOptions": mode_and_effort_options(&mode),
                            }}),
                            None if self.offers_fast.load(Ordering::SeqCst) => {
                                json!({"jsonrpc": "2.0", "id": id, "result": {
                                    "configOptions": fast_options(true),
                                }})
                            }
                            None => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
                        }
                    };
                    if self.hold_next_load.swap(false, Ordering::SeqCst) {
                        let held = self.clone();
                        let writer = Arc::clone(&writer);
                        tokio::spawn(async move {
                            loop {
                                let released = held.loads_released.notified();
                                if held.load_released.load(Ordering::SeqCst) {
                                    break;
                                }
                                released.await;
                            }
                            if write_line(&writer, &reply).await {
                                held.held_load_answered.store(true, Ordering::SeqCst);
                                held.changed.notify_waiters();
                            }
                        });
                        continue;
                    }
                    if self.hold_loads.load(Ordering::SeqCst) {
                        let held = self.clone();
                        let writer = Arc::clone(&writer);
                        tokio::spawn(async move {
                            held.loads_released_now().await;
                            let _sent = write_line(&writer, &reply).await;
                        });
                        continue;
                    }
                    reply
                }
                "session/close" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
                _ => json!({"jsonrpc": "2.0", "id": id, "error": {
                    "code": -32601, "message": "method not found",
                }}),
            };
            let is_setting = method == "session/set_config_option";
            if is_setting && self.hold_settings.load(Ordering::SeqCst) {
                let held = self.clone();
                let writer = Arc::clone(&writer);
                tokio::spawn(async move {
                    held.settings_released_now().await;
                    if write_line(&writer, &reply).await {
                        held.record_setting_answer();
                    }
                });
                continue;
            }
            if !write_line(&writer, &reply).await {
                return;
            }
            if is_setting {
                self.record_setting_answer();
            }
        }
        // Script controls may still own the split writer. Explicit shutdown
        // delivers EOF even while the test retains its handle to the agent.
        let _closed = writer.lock().await.shutdown().await;
        self.writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }

    fn record_setting_answer(&self) {
        self.settings_answered.fetch_add(1, Ordering::SeqCst);
        self.changed.notify_waiters();
    }

    /// Resolves once load answers are no longer held.
    async fn loads_released_now(&self) {
        loop {
            let released = self.loads_released.notified();
            if !self.hold_loads.load(Ordering::SeqCst) {
                return;
            }
            released.await;
        }
    }

    /// Resolves once setting answers are no longer held.
    async fn settings_released_now(&self) {
        loop {
            let released = self.settings_released.notified();
            if !self.hold_settings.load(Ordering::SeqCst) {
                return;
            }
            released.await;
        }
    }
}

/// The agent's one effort setting, currently `value`.
fn effort_options(value: &str) -> Value {
    json!([{
        "id": "effort", "name": "Effort", "category": "thought_level", "type": "select",
        "currentValue": value,
        "options": [{"value": "medium", "name": "Medium"}, {"value": "high", "name": "High"}],
    }])
}

fn fast_options(enabled: bool) -> Value {
    json!([{"id": "fast", "name": "Fast", "category": "model_config",
        "type": "boolean", "currentValue": enabled}])
}

/// A mode select option currently `mode`, and the effort setting.
fn mode_and_effort_options(mode: &str) -> Value {
    let mut options = effort_options("medium");
    if let Some(options) = options.as_array_mut() {
        options.push(json!({
            "id": "mode", "name": "Mode", "category": "mode", "type": "select",
            "currentValue": mode,
            "options": [
                {"value": "default", "name": "Default"},
                {"value": "plan", "name": "Plan"},
                {"value": "auto", "name": "Auto"},
            ],
        }));
    }
    options
}

/// Writes one JSON-RPC line; false once the client end has closed.
async fn write_line(writer: &AgentWriter, reply: &Value) -> bool {
    let mut encoded = reply.to_string();
    encoded.push('\n');
    write_bytes(writer, encoded.as_bytes()).await
}

async fn write_bytes(writer: &AgentWriter, frame: &[u8]) -> bool {
    let mut writer = writer.lock().await;
    writer.write_all(frame).await.is_ok() && writer.flush().await.is_ok()
}
