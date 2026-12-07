//! V14 capture: one real provider turn on an isolated debug Host, read through the hub's
//! typed items after the hub applied them (not a pre-hub tap), and compared with witnesses
//! this process takes itself: the command run again, and the edited file read from disk.
//!
//! The agent is asked to run one shell command and to write one file in a private scratch
//! folder. Every typed change the hub emits is kept as JSONL. With `--drop-input-control`
//! (and `CODEX_ROUTER_DEBUG_DROP_TOOL_INPUT` set, debug builds only) the projection
//! withholds tool input before publication, and the capture passes only if the command
//! check then fails: the negative control.

use codex_router_host::{
    CollaborationRuntime, CollaborationRuntimeInputs, ExternalProviderLaunchBinding,
    ExternalProviderStartup,
};
use codex_router_secret_store::{SecretStore, file_backend::FileSecretStore, model::SecretKey};
use serde_json::{Value, json};
use std::{
    io::Write as _,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use switchboard_session_events::TypedItemChange;
use switchboard_session_payloads::{
    AssistantBody, FileDiff, Item, ItemBody, ToolAction, ToolCall, ToolState,
};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

type CaptureResult<T> = Result<T, Box<dyn std::error::Error>>;

const OWNER: &str = "typed-capture-owner";
const WITNESS_COMMAND: &str = "printf 'typed-capture\\n'";
const WITNESS_FILE: &str = "typed-capture.txt";
const WITNESS_CONTENT: &str = "captured\n";
const USAGE: &str = "capture_typed_turns --provider claude|cursor|antigravity \
--run-directory /tmp/NAME --executable ABSOLUTE_PATH [--argument ARG]... \
[--claude-router-port PORT] [--bridge ABSOLUTE_PATH] [--after-new JSON]... \
--out FILE.jsonl [--drop-input-control]\n\
RUN_DIRECTORY: an existing owner-private direct child of /tmp; for Claude it holds the \
debug Router snapshot in router/ (as provider-only-debug-host). --after-new sends one raw \
ACP request {\"method\":..,\"params\":{..}} after session/new, with sessionId filled in \
(use it to choose the model). Debug build only.";

struct Options {
    provider: String,
    run_directory: PathBuf,
    executable: PathBuf,
    arguments: Vec<String>,
    claude_router_port: Option<u16>,
    bridge: Option<PathBuf>,
    after_new: Vec<Value>,
    out: PathBuf,
    drop_input_control: bool,
}

#[tokio::main]
async fn main() -> CaptureResult<()> {
    let options = parse_options(std::env::args().skip(1).collect())?;
    if !cfg!(debug_assertions) {
        return Err("debug build required".into());
    }
    let control_set = std::env::var_os(acp_client_runtime::DEBUG_DROP_TOOL_INPUT_ENV).is_some();
    if control_set != options.drop_input_control {
        return Err(format!(
            "--drop-input-control and {} must be given together",
            acp_client_runtime::DEBUG_DROP_TOOL_INPUT_ENV
        )
        .into());
    }
    validate_private_directory(&options.run_directory)?;
    if options.run_directory.canonicalize()?.parent()
        != Some(Path::new("/tmp").canonicalize()?.as_path())
    {
        return Err("run directory must be a direct child of /tmp".into());
    }
    let scratch = private_child(&options.run_directory, "scratch")?;
    let (binding, endpoint) = provider_binding(&options)?;
    let service_directory = private_child(&options.run_directory, "agent-communication")?;
    let runtime = CollaborationRuntime::start_with_external_providers(
        CollaborationRuntimeInputs {
            owner_human_id: Some(message_board::HumanId::try_from(OWNER.to_owned())?),
            directory: service_directory.clone(),
            codex_home: private_child(&options.run_directory, "empty-codex-catalog")?,
            backend_socket: options.run_directory.join("unused-native.sock"),
            mcp_bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
            native_schema: None,
            peer_registry_directory: None,
            remote_control_server_name: None,
        },
        vec![ExternalProviderStartup::Launch(binding)],
    )
    .await?;
    let captured = capture_turn(&runtime, &service_directory, &scratch, endpoint, &options).await;
    let stopped = runtime.shutdown().await;
    let report = captured?;
    stopped?;
    println!("{report}");
    if report.get("passed") == Some(&Value::Bool(true)) {
        Ok(())
    } else {
        Err("V14 capture did not pass; see the report".into())
    }
}

fn parse_options(arguments: Vec<String>) -> CaptureResult<Options> {
    let mut provider = None;
    let mut run_directory = None;
    let mut executable = None;
    let mut out = None;
    let mut options = Options {
        provider: String::new(),
        run_directory: PathBuf::new(),
        executable: PathBuf::new(),
        arguments: Vec::new(),
        claude_router_port: None,
        bridge: None,
        after_new: Vec::new(),
        out: PathBuf::new(),
        drop_input_control: false,
    };
    let mut remaining = arguments.into_iter();
    while let Some(flag) = remaining.next() {
        if flag == "--drop-input-control" {
            options.drop_input_control = true;
            continue;
        }
        if flag == "--help" {
            println!("{USAGE}");
            std::process::exit(0);
        }
        let value = remaining.next().ok_or(USAGE)?;
        match flag.as_str() {
            "--provider" => provider = Some(value),
            "--run-directory" => run_directory = Some(PathBuf::from(value)),
            "--executable" => executable = Some(PathBuf::from(value)),
            "--argument" => options.arguments.push(value),
            "--claude-router-port" => options.claude_router_port = Some(value.parse()?),
            "--bridge" => options.bridge = Some(PathBuf::from(value)),
            "--after-new" => options.after_new.push(serde_json::from_str(&value)?),
            "--out" => out = Some(PathBuf::from(value)),
            _ => return Err(USAGE.into()),
        }
    }
    options.provider = provider.ok_or(USAGE)?;
    options.run_directory = run_directory.ok_or(USAGE)?;
    options.executable = executable.ok_or(USAGE)?;
    options.out = out.ok_or(USAGE)?;
    if !options.executable.is_absolute() || !options.executable.is_file() {
        return Err("--executable must be an absolute file path".into());
    }
    Ok(options)
}

fn provider_binding(
    options: &Options,
) -> CaptureResult<(ExternalProviderLaunchBinding, &'static str)> {
    let executable = options.executable.clone();
    let arguments = options.arguments.clone();
    match options.provider.as_str() {
        "claude" => {
            let port = options
                .claude_router_port
                .ok_or("Claude needs --claude-router-port for the debug Router")?;
            let router_root = options.run_directory.join("router");
            validate_private_directory(&router_root)?;
            let store = FileSecretStore::open_read_only(router_root.join("secrets"))?;
            let token = store.read_secret(&SecretKey::new("local_router_token")?)?;
            let mut binding = ExternalProviderLaunchBinding::claude(executable, arguments)?;
            binding.launch.environment = vec![
                (
                    "ANTHROPIC_BASE_URL".to_owned(),
                    format!("http://127.0.0.1:{port}/anthropic"),
                ),
                (
                    "ANTHROPIC_AUTH_TOKEN".to_owned(),
                    token.expose_secret().to_owned(),
                ),
            ];
            Ok((binding, "claude-local"))
        }
        "cursor" => Ok((
            ExternalProviderLaunchBinding::cursor(executable, arguments)?,
            "cursor-local",
        )),
        "antigravity" => {
            let bridge = options
                .bridge
                .clone()
                .ok_or("Antigravity needs --bridge for the Router's MCP stdio bridge")?;
            Ok((
                ExternalProviderLaunchBinding::antigravity(executable, arguments)?
                    .with_mcp_stdio_bridge(codex_router_host::McpStdioBridge {
                        executable: bridge,
                        arguments: vec!["mcp-stdio-bridge".to_owned()],
                    }),
                "antigravity-local",
            ))
        }
        _ => Err(USAGE.into()),
    }
}

async fn capture_turn(
    runtime: &CollaborationRuntime,
    service_directory: &Path,
    scratch: &Path,
    endpoint: &str,
    options: &Options,
) -> CaptureResult<Value> {
    let mut acp = AcpConnection::connect(&service_directory.join("codex-acp.sock")).await?;
    let initialized = acp
        .request(
            "initialize",
            json!({"protocolVersion":1,"clientCapabilities":{},"_meta":{
                "router":{"actor":{"kind":"human","humanId":OWNER}},
                "sessionProfile":{"version":1,"elements":[]}}}),
        )
        .await?;
    require_result("initialize", &initialized)?;
    let created = acp
        .request(
            "session/new",
            json!({"cwd":scratch,"mcpServers":[],"_meta":{"router":{"endpoint":endpoint}}}),
        )
        .await?;
    require_result("session/new", &created)?;
    let session_id = created
        .pointer("/result/sessionId")
        .and_then(Value::as_str)
        .ok_or("session/new returned no sessionId")?
        .to_owned();
    let session_ref = created
        .pointer("/result/_meta/router/sessionRef")
        .cloned()
        .ok_or("session/new returned no sessionRef")?;
    for request in &options.after_new {
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .ok_or("--after-new needs a method")?;
        let mut params = request.get("params").cloned().unwrap_or_else(|| json!({}));
        if let Some(object) = params.as_object_mut() {
            object.insert("sessionId".to_owned(), json!(session_id));
        }
        let answer = acp.request(method, params).await?;
        require_result(method, &answer)?;
    }
    let attachment = runtime
        .subscribe_provider_typed_items_for_test(serde_json::from_value(session_ref)?)
        .await?;
    let changes = Arc::new(Mutex::new(Vec::new()));
    let collector = {
        let changes = Arc::clone(&changes);
        let mut receiver = attachment.receiver;
        tokio::spawn(async move {
            while let Ok(change) = receiver.recv().await {
                changes
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(change);
            }
        })
    };
    let prompt = format!(
        "Do exactly two things, then stop. First run this shell command and show its \
         output: {WITNESS_COMMAND}. Second, create the file {WITNESS_FILE} in the current \
         folder containing exactly the text `captured` followed by one newline."
    );
    let answered = acp
        .request(
            "session/prompt",
            json!({"sessionId":session_id,"prompt":[{"type":"text","text":prompt}]}),
        )
        .await?;
    require_result("session/prompt", &answered)?;
    let after = runtime
        .subscribe_provider_typed_items_for_test(serde_json::from_value(
            created
                .pointer("/result/_meta/router/sessionRef")
                .cloned()
                .ok_or("sessionRef")?,
        )?)
        .await?;
    collector.abort();
    let changes = changes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    write_capture(&options.out, &changes, &after.snapshot.items)?;
    Ok(judge(
        &after.snapshot.items,
        scratch,
        options.drop_input_control,
    ))
}

fn require_result(method: &str, answer: &Value) -> CaptureResult<()> {
    if answer.get("error").is_some() {
        return Err(format!("{method} failed: {answer}").into());
    }
    Ok(())
}

fn write_capture(out: &Path, changes: &[TypedItemChange], snapshot: &[Item]) -> CaptureResult<()> {
    let mut file = std::fs::File::create(out)?;
    for change in changes {
        let line = match change {
            TypedItemChange::Placed(item) => json!({"change":"placed","item":item}),
            TypedItemChange::Updated(item) => json!({"change":"updated","item":item}),
            TypedItemChange::Completed(id) => json!({"change":"completed","id":id}),
            TypedItemChange::Reset { replay_epoch } => {
                json!({"change":"reset","replayEpoch":replay_epoch})
            }
        };
        writeln!(file, "{line}")?;
    }
    writeln!(file, "{}", json!({"snapshot": snapshot}))?;
    Ok(())
}

fn tool_calls(items: &[Item]) -> impl Iterator<Item = &ToolCall> {
    items.iter().filter_map(|item| match &item.body {
        ItemBody::Assistant {
            body: AssistantBody::ToolCall { call },
            ..
        } => Some(&**call),
        _ => None,
    })
}

/// Compare the items with witnesses this process takes itself.
fn judge(items: &[Item], scratch: &Path, drop_input_control: bool) -> Value {
    let witness = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(WITNESS_COMMAND)
        .current_dir(scratch)
        .output();
    let (witness_stdout, witness_exit) = match &witness {
        Ok(output) => (
            String::from_utf8_lossy(&output.stdout).into_owned(),
            output.status.code(),
        ),
        Err(_) => (String::new(), None),
    };
    let shell = tool_calls(items).find_map(|call| match (&call.action, &call.state) {
        (ToolAction::Shell { command, .. }, state) if command.text().contains("typed-capture") => {
            Some((command.text().to_owned(), state.clone()))
        }
        _ => None,
    });
    let command_seen = shell.is_some();
    let (output_seen, exit_code_seen) = match shell.as_ref().map(|(_, state)| state) {
        Some(ToolState::Completed { output, exit_code })
        | Some(ToolState::Failed {
            output, exit_code, ..
        }) => (
            output
                .as_ref()
                .is_some_and(|output| output.text().contains(witness_stdout.trim())),
            exit_code.is_some() && *exit_code == witness_exit,
        ),
        _ => (false, false),
    };
    let on_disk = std::fs::read_to_string(scratch.join(WITNESS_FILE)).ok();
    let change_seen = tool_calls(items).any(|call| match &call.action {
        ToolAction::FileChange { changes } => changes.iter().any(|change| {
            change.path.ends_with(WITNESS_FILE)
                && matches!(&change.diff, Some(FileDiff::Texts { new, .. })
                    if on_disk.as_deref() == Some(new.as_str()))
        }),
        _ => false,
    });
    let checks = json!({
        "commandInItem": command_seen,
        "outputMatchesWitness": output_seen,
        "exitCodeMatchesWitness": exit_code_seen,
        "fileOnDisk": on_disk.as_deref() == Some(WITNESS_CONTENT),
        "fileChangeMatchesDisk": change_seen,
    });
    let all = [command_seen, output_seen, exit_code_seen, change_seen]
        .into_iter()
        .all(|passed| passed)
        && on_disk.as_deref() == Some(WITNESS_CONTENT);
    json!({
        "kind": "typedTurnCapture",
        "dropInputControl": drop_input_control,
        "checks": checks,
        "witness": {"command": WITNESS_COMMAND, "stdout": witness_stdout, "exitCode": witness_exit},
        // The negative control passes only when the withheld input makes the check fail.
        "passed": if drop_input_control { !command_seen } else { all },
    })
}

struct AcpConnection {
    write: tokio::net::unix::OwnedWriteHalf,
    lines: tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
    next_request: u64,
}

impl AcpConnection {
    async fn connect(socket: &Path) -> CaptureResult<Self> {
        let (read, write) = tokio::net::UnixStream::connect(socket).await?.into_split();
        Ok(Self {
            write,
            lines: BufReader::new(read).lines(),
            next_request: 0,
        })
    }

    /// Sends one request and returns its response; notifications and other frames are
    /// skipped (the capture reads the turn through the hub, not this connection).
    async fn request(&mut self, method: &str, params: Value) -> CaptureResult<Value> {
        self.next_request += 1;
        let id = self.next_request;
        let frame = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        self.write
            .write_all(format!("{frame}\n").as_bytes())
            .await?;
        loop {
            let line = self.lines.next_line().await?.ok_or("ACP socket closed")?;
            let frame: Value = serde_json::from_str(&line)?;
            if frame.get("method").is_none() && frame.get("id") == Some(&json!(id)) {
                return Ok(frame);
            }
        }
    }
}

fn private_child(parent: &Path, name: &str) -> CaptureResult<PathBuf> {
    let child = parent.join(name);
    if !child.exists() {
        std::fs::DirBuilder::new().mode(0o700).create(&child)?;
    }
    validate_private_directory(&child)?;
    Ok(child)
}

fn validate_private_directory(directory: &Path) -> CaptureResult<()> {
    let metadata = std::fs::symlink_metadata(directory)?;
    if !directory.is_absolute()
        || !metadata.is_dir()
        || metadata.uid() != rustix::process::getuid().as_raw()
        || metadata.permissions().mode() & 0o077 != 0
        || directory.canonicalize()? != directory
    {
        return Err("runtime directories must be canonical owner-private directories".into());
    }
    Ok(())
}
