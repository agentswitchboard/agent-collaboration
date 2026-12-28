//! The installed Antigravity in a pane of a real Rex hears of each message and reads it: while its
//! owner looks at the pane, while they look at another one, after a turn that it was working on,
//! after a restart of the Host, and after an update renamed the file it runs from.
//!
//! Real and stood in for as in the journey of Claude Code. The program is a copy of the installed
//! file. One more stand-in: no Rex app runs here, so the test introduces itself to its own Rex
//! server as an `app`, attaches to the session and moves the focus, as the app does.

use std::{
    path::Path,
    sync::{Arc, Mutex},
};

use collaboration_central_tokio::test_support::start_session_link_fixture;
use futures_util::{SinkExt as _, StreamExt as _};
use router_clock::ManualClock;
use serde_json::{Value, json};
use switchboard_central_link::DialAddress;
use switchboard_rex_delivery::{binding_registry::RexChatState, domain::REX_INBOX_NUDGE_TEXT};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest as _};

use super::super::interactive_admission_startup::{
    CURSOR_CHAT, admit_with_owner_approval, enroll, start_runtime,
};
use super::{
    ChatInRex, LONG_TASK, Writer, built, serve_operator, stop_host, until_connected,
    within_the_limit,
};

const READY: &str = "? for shortcuts";
const WHICH_CHAT: &str = "Which conversation is this?";
const WHO_AM_I: &str = "Who are you in the Switchboard?";

/// What the stand-in for the model does when a prompt holds the words.
type Orders = Vec<(&'static str, String)>;

/// What a test reads while the stand-in goes on writing.
type Kept = Arc<Mutex<Vec<String>>>;

/// The model and all it was sent: whole requests, and in short what was new in each.
struct Model {
    address: String,
    heard: Kept,
    course: Kept,
}
impl Model {
    /// Runs the command that belongs to a prompt, and answers its result with one word.
    async fn start(orders: Orders, finish: Arc<tokio::sync::Notify>) -> Self {
        let (heard, course) = (Kept::default(), Kept::default());
        let kept = (heard.clone(), course.clone());
        let orders = Arc::new(orders);
        let answer = move |uri: axum::http::Uri, body: String| {
            let (heard, course) = kept.clone();
            let (orders, finish) = (orders.clone(), finish.clone());
            async move {
                let request: Value = serde_json::from_str(&body).unwrap_or_default();
                let mut part = json!({"text": "ok"});
                let mut slow = false;
                if request["tools"].is_array() {
                    let new = request["contents"]
                        .as_array()
                        .and_then(|contents| contents.last())
                        .and_then(|last| last["parts"].as_array())
                        .cloned()
                        .unwrap_or_default();
                    let result = new.iter().find_map(|part| part.get("functionResponse"));
                    let said: String = new
                        .iter()
                        .filter_map(|part| part["text"].as_str())
                        .collect();
                    slow = said.contains(LONG_TASK);
                    let order = orders.iter().find(|(words, _)| said.contains(words));
                    let mut course = course.lock().unwrap();
                    if let Some(result) = result {
                        let output = result["response"]["output"].as_str().unwrap_or_default();
                        course.push(format!("the command's result: {output}"));
                        part = json!({"text": "done"});
                    } else if let Some((words, command)) = order {
                        course.push(format!(
                            "the chat was told: {words}\nthe model runs: {command}"
                        ));
                        part = json!({"functionCall": {"name": "run_command", "args": {
                            "CommandLine": command,
                            "WaitMsBeforeAsync": 10_000,
                            "toolSummary": "run the command",
                        }}});
                    }
                    heard.lock().unwrap().push(body);
                }
                if slow {
                    finish.notified().await;
                }
                let answer = json!({
                    "candidates": [{"content": {"role": "model", "parts": [part]}, "finishReason": "STOP", "index": 0}],
                    "usageMetadata": {"promptTokenCount": 1, "candidatesTokenCount": 1, "totalTokenCount": 2},
                });
                if uri.path().contains(":stream") {
                    let stream = format!("data: {answer}\r\n\r\n");
                    ([("content-type", "text/event-stream")], stream)
                } else {
                    ([("content-type", "application/json")], answer.to_string())
                }
            }
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let routes = axum::Router::new().fallback(answer);
        tokio::spawn(async move { axum::serve(listener, routes).await });
        Self {
            address,
            heard,
            course,
        }
    }
    fn has_read(&self, body: &str) -> bool {
        let course = self.course.lock().unwrap();
        course
            .iter()
            .any(|step| step.starts_with("the command's result") && step.contains(body))
    }
}

/// Stands in for the Rex app on the owner's screen.
struct RexApp {
    requests: futures_util::stream::SplitSink<
        tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>,
        Message,
    >,
    answers: tokio::sync::mpsc::UnboundedReceiver<Value>,
    session: String,
}
impl RexApp {
    /// Shows the session of the chat, whose only window is in front.
    async fn look_at(chat: &ChatInRex) -> Self {
        let socket = tokio::net::UnixStream::connect(chat.folder.path().join("s"))
            .await
            .unwrap();
        let mut request = "ws://rex/api/control".into_client_request().unwrap();
        request
            .headers_mut()
            .insert("Sec-WebSocket-Protocol", "rex.control.v1".parse().unwrap());
        let (socket, _) = tokio_tungstenite::client_async(request, socket)
            .await
            .unwrap();
        let (requests, mut incoming) = socket.split();
        let (heard, answers) = tokio::sync::mpsc::unbounded_channel();
        // Reads all the time, so that Rex gets an answer when it asks whether the app still lives.
        tokio::spawn(async move {
            while let Some(Ok(frame)) = incoming.next().await {
                let Ok(text) = frame.to_text() else { continue };
                let frame: Value = serde_json::from_str(text).unwrap_or_default();
                if frame["type"] != "event" && !frame.is_null() && heard.send(frame).is_err() {
                    return;
                }
            }
        });
        let mut app = Self {
            requests,
            answers,
            session: chat.session.clone(),
        };
        let hello = json!({"type": "hello", "api_revision": 41, "client": {
            "kind": "app", "platform": "macos", "name": "stand-in", "version": "1.0.2-preview.3",
        }});
        app.send(hello).await;
        assert_eq!(app.answers.recv().await.unwrap()["type"], "welcome");
        app.ask("session.attach", json!({})).await;
        app
    }
    async fn send(&mut self, frame: Value) {
        let frame = Message::text(frame.to_string());
        self.requests.send(frame).await.unwrap();
    }
    async fn ask(&mut self, method: &str, mut payload: Value) -> Value {
        payload["session_id"] = json!(self.session);
        let request =
            json!({"type": "request", "id": method, "method": method, "payload": payload});
        self.send(request).await;
        let answer = self.answers.recv().await.unwrap();
        assert_eq!(
            (&answer["type"], &answer["id"]),
            (&json!("response"), &json!(method)),
            "{answer}"
        );
        answer["payload"].clone()
    }
}

/// Copies the installed program and lets it run exactly these commands without a question.
fn prepare_home(home: &Path, orders: &Orders) -> String {
    let settings = home.join(".gemini/antigravity-cli");
    std::fs::create_dir_all(settings.join("cache")).unwrap();
    std::fs::write(
        settings.join("cache/onboarding.json"),
        r#"{"onboardingComplete": true, "consumerOnboardingComplete": true}"#,
    )
    .unwrap();
    let allowed: Vec<_> = orders
        .iter()
        .map(|(_, command)| format!("command({command})"))
        .collect();
    let content = json!({
        "modelProvider": "gemini",
        "permissions": {"allow": allowed},
        "trustedWorkspaces": [home.join("work")],
    });
    std::fs::write(settings.join("settings.json"), content.to_string()).unwrap();
    std::fs::create_dir(home.join("bin")).unwrap();
    let program = home.join("bin/agy");
    std::fs::copy(
        std::env::home_dir().unwrap().join(".local/bin/agy"),
        &program,
    )
    .unwrap();
    program.display().to_string()
}

async fn until_ready(chat: &ChatInRex) {
    chat.until("Antigravity waits for a prompt", async |chat| {
        chat.screen().await.contains(READY)
    })
    .await;
}

/// Its owner types a prompt.
async fn say(chat: &ChatInRex, prompt: &str) {
    until_ready(chat).await;
    chat.call("input", json!({"parts": [{"text": prompt}]}))
        .await;
    chat.until("the prompt stands in the input line", async |chat| {
        chat.screen().await.contains(prompt)
    })
    .await;
    chat.call("input", json!({"parts": [{"key": "enter"}]}))
        .await;
}

/// The state of the pane and all that is new for the model, without the paths of this Mac.
async fn note(record: &mut Vec<String>, title: &str, chat: &ChatInRex, model: &Model, root: &Path) {
    let session = json!({"session_id": chat.session}).to_string();
    let clients = chat
        .rex(&["api", "call", "session.list_clients", &session])
        .await
        .unwrap();
    let view = chat
        .rex(&["api", "call", "session.view", &session])
        .await
        .unwrap();
    let front = view["windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|window| window["window_id"] == view["active_window_id"])
        .unwrap();
    let apps = clients["clients"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|client| client["info"]["kind"] == "app")
        .count();
    let process = chat.call("process", json!({})).await;
    let course = std::mem::take(&mut *model.course.lock().unwrap()).join("\n");
    let text = format!(
        "## {title}\n\nRex apps that show the session: {apps}; the chat's pane is in front: {}; Rex calls the program {}, process {}\n\nThe model:\n```\n{course}\n```\n\nThe screen:\n```\n{}\n```\n",
        front["focused_block_id"] == json!(chat.block),
        process["foreground"]["name"],
        process["foreground"]["pid"],
        chat.screen().await
    );
    let owner = std::env::home_dir().unwrap();
    record.push(
        text.replace(chat.folder.path().to_str().unwrap(), "<the test's folder>")
            .replace(root.to_str().unwrap(), "<the Router's folder>")
            .replace(owner.to_str().unwrap(), "<home>"),
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs Rex 1.0.2, Antigravity, and AGENT_COLLABORATION_BINARY naming the built program, signed with scripts/cargo_debug_signing_runner.sh --sign-only"]
async fn an_antigravity_chat_in_rex_hears_of_each_message_and_reads_it() {
    within_the_limit(antigravity_journey()).await;
}
async fn antigravity_journey() {
    let collaboration = built("AGENT_COLLABORATION_BINARY");
    let clock = Arc::new(ManualClock::new("2030-03-17T17:48:55Z".parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    central.seat_owner_for_session_approvals().await.unwrap();
    let parent = collaboration_central_tokio::test_support::socket_root().unwrap();
    let enrolled = Arc::new(enroll(&central, parent.path(), clock.clone()).await);
    let root = enrolled.root().to_owned();
    let machine = enrolled.address.machine_id.clone();
    std::fs::write(
        root.join("settings.jsonc"),
        r#"{"rex_fallback":{"enabled":true}}"#,
    )
    .unwrap();
    let link = DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .unwrap();
    let runtime = start_runtime(&root, &enrolled, &link, clock.clone()).await;
    until_connected(&runtime, &clock).await;
    let writer = admit_with_owner_approval(&central, &root, &runtime, CURSOR_CHAT, "cursor").await;

    let mut chat = ChatInRex::start_server().await;
    let home = chat.folder.path().to_owned();
    let (program, service) = (collaboration.display(), root.display());
    let orders = vec![
        (
            WHICH_CHAT,
            format!(
                "env | grep ^ANTIGRAVITY_CONVERSATION_ID= > {}/chat",
                home.display()
            ),
        ),
        (
            WHO_AM_I,
            // Finds no service here, and says its pane to the Router of its environment.
            format!("{program} whoami"),
        ),
        (
            REX_INBOX_NUDGE_TEXT,
            format!("{program} message inbox --json --service-directory {service}"),
        ),
    ];
    let antigravity = prepare_home(&home, &orders);
    let finish = Arc::new(tokio::sync::Notify::new());
    let model = Model::start(orders, finish.clone()).await;
    let environment = [
        ("GEMINI_API_KEY", "made-up"),
        ("GOOGLE_GEMINI_BASE_URL", model.address.as_str()),
    ];
    chat.open(&root, &environment, &[&antigravity]).await;

    // Antigravity names its chat only to the commands that it runs.
    say(&chat, WHICH_CHAT).await;
    chat.until("the chat's name is known", async |_| {
        std::fs::read_to_string(home.join("chat")).is_ok_and(|name| name.ends_with('\n'))
    })
    .await;
    let name = std::fs::read_to_string(home.join("chat")).unwrap();
    let name = name.trim().split_once('=').unwrap().1.to_owned();
    admit_with_owner_approval(&central, &root, &runtime, &name, "antigravity").await;

    // Any command of the chat binds its pane.
    let operator = serve_operator(&root, &runtime);
    let panes = |runtime: &super::CollaborationRuntime| {
        let rex = runtime.rex_binding.as_ref().unwrap();
        rex.registrar.services.registry.report()
    };
    say(&chat, WHO_AM_I).await;
    chat.until("the pane is asked for", async |_| {
        !panes(&runtime).is_empty()
    })
    .await;
    let asked = panes(&runtime);
    assert!(
        matches!(asked.as_slice(), [(_, chat)] if matches!(chat.state, RexChatState::Bound(_))),
        "{asked:?}"
    );
    let writer = Writer {
        root: &root,
        token_file: Path::new(&writer.token_file_path),
        machine: &machine,
        clock: &clock,
        to: &name,
    };
    let mut record =
        vec!["# A chat of the installed Antigravity in a pane of a real Rex\n".to_owned()];
    let read = async |body: &str| {
        chat.until("the chat has read the message", async |_| {
            model.has_read(body)
        })
        .await;
        until_ready(&chat).await;
    };
    let deliver = async |body: &str, runtime: &super::CollaborationRuntime| {
        until_ready(&chat).await;
        writer
            .write_and_wait(body, runtime, &chat, &model.heard)
            .await;
        read(body).await;
    };
    note(
        &mut record,
        "bound by a command of the chat",
        &chat,
        &model,
        &root,
    )
    .await;

    let mut app = RexApp::look_at(&chat).await;
    until_ready(&chat).await;
    let body = "written while the owner looks at the chat";
    writer
        .write_to_a_watched_chat(body, &runtime, &chat, &model.heard)
        .await;
    read(body).await;
    note(&mut record, "(a) the pane in focus", &chat, &model, &root).await;

    let other = [
        "window",
        "new",
        "-s",
        &chat.session,
        "--shell=none",
        "--json",
        "--",
        "/bin/cat",
    ];
    chat.rex(&other).await.unwrap();
    deliver("written while the owner looks at another pane", &runtime).await;
    note(
        &mut record,
        "(b) another pane in focus",
        &chat,
        &model,
        &root,
    )
    .await;

    say(&chat, LONG_TASK).await;
    let body = "written while the chat works on something";
    writer
        .write_to_a_working_chat(body, &runtime, &chat, &model.heard, &finish)
        .await;
    read(body).await;
    note(
        &mut record,
        "(e) written during a turn, told after it",
        &chat,
        &model,
        &root,
    )
    .await;

    // Another run of the Host. The chat does nothing.
    operator.abort();
    let _aborted = operator.await;
    stop_host(runtime, &clock).await;
    let runtime = start_runtime(&root, &enrolled, &link, clock.clone()).await;
    until_connected(&runtime, &clock).await;
    deliver("written after a restart of the Host", &runtime).await;
    note(
        &mut record,
        "(c) after a restart of the Host",
        &chat,
        &model,
        &root,
    )
    .await;

    // What an update of Antigravity does to the file of a running one.
    std::fs::rename(home.join("bin/agy"), home.join("bin/agy.123.old")).unwrap();
    app.ask("session.focus_block", json!({"block_id": chat.block}))
        .await;
    deliver("written after the program's file was renamed", &runtime).await;
    let renamed = chat.call("process", json!({})).await;
    assert_eq!(renamed["foreground"]["name"], "agy.123.old");
    note(
        &mut record,
        "(d) after its file was renamed, in focus again",
        &chat,
        &model,
        &root,
    )
    .await;

    if let Some(file) = std::env::var_os("REX_TEST_RECORD") {
        std::fs::write(file, record.join("\n")).unwrap();
    }
    stop_host(runtime, &clock).await;
    central.close().await.unwrap();
}
