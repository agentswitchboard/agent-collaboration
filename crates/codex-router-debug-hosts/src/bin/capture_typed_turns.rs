//! V14 capture: one real provider turn on an isolated debug Host, read through the hub's
//! typed items after the hub applied them (not a pre-hub tap), and compared with witnesses
//! this process takes itself: the command run again, and the edited file read from disk.
//!
//! The agent is asked to run one shell command and to write one file in a private scratch
//! folder. Every typed change the hub emits is drained from one subscription, replayed onto
//! its starting snapshot, and must pass through the hub's snapshot taken after the turn; a
//! lagged or closed subscription fails the capture. Every captured item must read back
//! through the `Item` contract. All changes are kept as JSONL.
//!
//! With `--drop-input-control` (and `CODEX_ROUTER_DEBUG_DROP_TOOL_INPUT` set, debug builds
//! only) the projection withholds tool input before publication; the capture then passes
//! only when the witness call is still seen, as an execute call whose action is "not
//! reported" and whose output is the witness output, and no shell command is published.

mod provider_command;
use codex_router_host::{
    CollaborationRuntime, CollaborationRuntimeInputs, ExternalProviderLaunchBinding,
    ExternalProviderStartup,
};
use codex_router_secret_store::{SecretStore, file_backend::FileSecretStore, model::SecretKey};
use provider_command::ProviderCommand;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::Write as _,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};
use switchboard_session_events::{ITEM_LIMIT_BYTES, TypedItemChange, TypedItemsSnapshot};
use switchboard_session_payloads::{
    AssistantBody, FileDiff, Item, ItemBody, ToolAction, ToolCall, ToolKind, ToolState,
};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::sync::{
    broadcast::{
        self,
        error::{RecvError, TryRecvError},
    },
    oneshot,
};

type CaptureResult<T> = Result<T, Box<dyn std::error::Error>>;

const OWNER: &str = "typed-capture-owner";
/// No trailing newline, so the witness output has no whitespace a provider might trim.
const WITNESS_COMMAND: &str = "printf 'typed-capture'";
const WITNESS_FILE: &str = "typed-capture.txt";
const WITNESS_CONTENT: &str = "captured\n";
/// The longest Unix socket path macOS accepts (`sun_path` is 104 bytes with its NUL).
const SOCKET_PATH_LIMIT: usize = 103;
const USAGE: &str = "capture_typed_turns --provider claude|cursor|antigravity \
--runtime-dir PATH (--claude-sdk-path ABSOLUTE_PATH | --executable ABSOLUTE_PATH [--argument ARG]...) \
[--claude-router-port PORT] [--bridge ABSOLUTE_PATH] [--after-new JSON]... \
--out FILE.jsonl [--drop-input-control]\n\
--runtime-dir: an existing canonical owner-private directory, short enough for the Host's \
sockets inside it; for Claude it holds the debug Router snapshot in router/ (as \
provider-only-debug-host). --after-new sends one raw ACP request \
{\"method\":..,\"params\":{..}} after session/new, with sessionId filled in (use it to \
choose the model). Debug build only.";

enum CaptureProvider {
    Claude(ProviderCommand),
    Cursor(ProviderCommand),
    Antigravity(ProviderCommand),
}

struct Options {
    provider: CaptureProvider,
    runtime_dir: PathBuf,
    claude_router_port: Option<u16>,
    bridge: Option<PathBuf>,
    after_new: Vec<Value>,
    out: PathBuf,
    drop_input_control: bool,
}

/// Installs the post-quantum TLS provider before the Tokio runtime exists.
fn main() -> CaptureResult<()> {
    switchboard_outbound_tls::install_post_quantum_tls_provider()?;
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(Box::pin(capture_turns()))
}

async fn capture_turns() -> CaptureResult<()> {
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
    validate_private_directory(&options.runtime_dir)?;
    let scratch = private_child(&options.runtime_dir, "scratch")?;
    let (binding, endpoint) = provider_binding(&options)?;
    let service_directory = private_child(&options.runtime_dir, "agent-communication")?;
    let acp_socket = service_directory.join("codex-acp.sock");
    if acp_socket.as_os_str().len() > SOCKET_PATH_LIMIT {
        return Err(format!(
            "--runtime-dir is too long: the ACP socket {} exceeds {SOCKET_PATH_LIMIT} bytes",
            acp_socket.display()
        )
        .into());
    }
    let own_program_policy = {
        #[cfg(all(target_os = "macos", debug_assertions))]
        {
            let mut pins = Vec::new();
            if let Ok(self_pin) = switchboard_local_peer_auth::PinnedTestProgram::current_process(
                switchboard_local_peer_auth::OwnProgram::Router,
            ) {
                pins.push(self_pin);
            }
            switchboard_local_peer_auth::OwnProgramPolicy::debug_build_with_pinned_test(pins)
        }
        #[cfg(not(all(target_os = "macos", debug_assertions)))]
        {
            switchboard_local_peer_auth::OwnProgramPolicy::for_current_build()
        }
    };
    let runtime = CollaborationRuntime::start_with_external_providers_and_policy(
        CollaborationRuntimeInputs {
            mcp_stdio_bridge: None,
            owner_human_id: Some(message_board::HumanId::try_from(OWNER.to_owned())?),
            directory: service_directory.clone(),
            codex_home: private_child(&options.runtime_dir, "empty-codex-catalog")?,
            backend_socket: options.runtime_dir.join("unused-native.sock"),
            mcp_bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
            native_schema: None,
            peer_registry_directory: None,
            remote_control_server_name: None,
        },
        vec![ExternalProviderStartup::Launch(Box::new(binding))],
        own_program_policy,
    )
    .await?;
    let captured = capture_turn(&runtime, &acp_socket, &scratch, endpoint, &options).await;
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
    let mut runtime_dir = None;
    let mut executable = None;
    let mut sdk_path = None;
    let mut out = None;
    let mut provider_args = Vec::new();
    let mut claude_router_port = None;
    let mut bridge = None;
    let mut after_new = Vec::new();
    let mut drop_input_control = false;
    let mut remaining = arguments.into_iter();
    while let Some(flag) = remaining.next() {
        if flag == "--drop-input-control" {
            drop_input_control = true;
            continue;
        }
        if flag == "--help" {
            println!("{USAGE}");
            std::process::exit(0);
        }
        let value = remaining.next().ok_or(USAGE)?;
        match flag.as_str() {
            "--provider" => provider = Some(value),
            "--runtime-dir" => runtime_dir = Some(PathBuf::from(value)),
            "--executable" => executable = Some(PathBuf::from(value)),
            "--argument" => provider_args.push(value),
            "--claude-sdk-path" => sdk_path = Some(PathBuf::from(value)),
            "--claude-router-port" => claude_router_port = Some(value.parse()?),
            "--bridge" => bridge = Some(PathBuf::from(value)),
            "--after-new" => after_new.push(serde_json::from_str(&value)?),
            "--out" => out = Some(PathBuf::from(value)),
            _ => return Err(USAGE.into()),
        }
    }
    let provider = match (provider.as_deref(), executable, sdk_path) {
        (Some("claude"), None, Some(path)) if provider_args.is_empty() => {
            CaptureProvider::Claude(ProviderCommand::claude_sdk(path)?)
        }
        (Some("claude"), _, _) => {
            return Err(
                "Claude requires --claude-sdk-path without --executable or --argument".into(),
            );
        }
        (Some(name @ ("cursor" | "antigravity")), Some(executable), None) => {
            if !executable.is_absolute() || !executable.is_file() {
                return Err("--executable must be an absolute file path".into());
            }
            let command = ProviderCommand {
                executable,
                arguments: provider_args,
            };
            if name == "cursor" {
                CaptureProvider::Cursor(command)
            } else {
                CaptureProvider::Antigravity(command)
            }
        }
        _ => return Err(USAGE.into()),
    };
    Ok(Options {
        provider,
        runtime_dir: runtime_dir.ok_or(USAGE)?,
        out: out.ok_or(USAGE)?,
        claude_router_port,
        bridge,
        after_new,
        drop_input_control,
    })
}

fn provider_binding(
    options: &Options,
) -> CaptureResult<(ExternalProviderLaunchBinding, &'static str)> {
    match &options.provider {
        CaptureProvider::Claude(command) => {
            let port = options
                .claude_router_port
                .ok_or("Claude needs --claude-router-port for the debug Router")?;
            let router_root = options.runtime_dir.join("router");
            validate_private_directory(&router_root)?;
            let store = FileSecretStore::open_read_only(router_root.join("secrets"))?;
            let token = store.read_secret(&SecretKey::new("local_router_token")?)?;
            let mut binding = command.claude_binding()?;
            binding.launch.environment.extend([
                (
                    "ANTHROPIC_BASE_URL".to_owned(),
                    format!("http://127.0.0.1:{port}/anthropic"),
                ),
                (
                    "ANTHROPIC_AUTH_TOKEN".to_owned(),
                    token.expose_secret().to_owned(),
                ),
            ]);
            Ok((binding, "claude-local"))
        }
        CaptureProvider::Cursor(command) => Ok((
            ExternalProviderLaunchBinding::cursor(
                command.executable.clone(),
                command.arguments.clone(),
            )?,
            "cursor-local",
        )),
        CaptureProvider::Antigravity(command) => {
            let bridge = options
                .bridge
                .clone()
                .ok_or("Antigravity needs --bridge for the Router's MCP stdio bridge")?;
            Ok((
                ExternalProviderLaunchBinding::antigravity(
                    command.executable.clone(),
                    command.arguments.clone(),
                )?
                .with_mcp_stdio_bridge(codex_router_host::McpStdioBridge {
                    executable: bridge,
                    arguments: vec!["mcp-stdio-bridge".to_owned()],
                }),
                "antigravity-local",
            ))
        }
    }
}

async fn capture_turn(
    runtime: &CollaborationRuntime,
    acp_socket: &Path,
    scratch: &Path,
    endpoint: &str,
    options: &Options,
) -> CaptureResult<Value> {
    let mut acp = AcpConnection::connect(acp_socket).await?;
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
    let start = runtime
        .subscribe_provider_typed_items_for_test(serde_json::from_value(session_ref.clone())?)
        .await?;
    let (stop, stopped) = oneshot::channel();
    let collector = tokio::spawn(collect_changes(start.receiver, stopped));
    let prompt = format!(
        "Do exactly two things, then stop. First run exactly this shell command and show \
         its output: {WITNESS_COMMAND}. Second, create the file {WITNESS_FILE} in the \
         current folder containing exactly the text `captured` followed by one newline."
    );
    let answered = acp
        .request(
            "session/prompt",
            json!({"sessionId":session_id,"prompt":[{"type":"text","text":prompt}]}),
        )
        .await?;
    require_result("session/prompt", &answered)?;
    // The end snapshot is taken under the hub's lock, so every change the hub applied
    // before it is already queued on the first subscription when the collector drains.
    let end = runtime
        .subscribe_provider_typed_items_for_test(serde_json::from_value(session_ref)?)
        .await?
        .snapshot;
    let _collector_still_running = stop.send(());
    let changes = collector.await??;
    write_capture(&options.out, &changes, &end.items)?;
    let replayed = replay_through(&start.snapshot, &changes, &end)?;
    for item in changes.iter().filter_map(change_item).chain(&end.items) {
        read_back(item)?;
    }
    let mut report = judge(&end.items, scratch, options.drop_input_control);
    if let Some(report) = report.as_object_mut() {
        report.insert("changesDrained".to_owned(), json!(changes.len()));
        report.insert("changesBeforeEndSnapshot".to_owned(), json!(replayed));
        report.insert("itemsReadBack".to_owned(), json!(true));
    }
    Ok(report)
}

/// Every change of one subscription, in order, until told to stop; then the queued rest.
/// A lagged subscription lost changes and a closed one ended early: both fail the capture.
async fn collect_changes(
    mut receiver: broadcast::Receiver<TypedItemChange>,
    mut stop: oneshot::Receiver<()>,
) -> Result<Vec<TypedItemChange>, String> {
    let mut changes = Vec::new();
    loop {
        tokio::select! {
            biased;
            received = receiver.recv() => match received {
                Ok(change) => changes.push(change),
                Err(RecvError::Lagged(missed)) => {
                    return Err(format!("the typed subscription lagged and lost {missed} changes"));
                }
                Err(RecvError::Closed) => {
                    return Err("the typed subscription closed before the turn ended".to_owned());
                }
            },
            _stop = &mut stop => break,
        }
    }
    loop {
        match receiver.try_recv() {
            Ok(change) => changes.push(change),
            Err(TryRecvError::Empty) => return Ok(changes),
            Err(TryRecvError::Lagged(missed)) => {
                return Err(format!(
                    "the typed subscription lagged and lost {missed} changes"
                ));
            }
            Err(TryRecvError::Closed) => {
                return Err("the typed subscription closed before it was drained".to_owned());
            }
        }
    }
}

/// Replays the changes onto the starting snapshot and requires the view to pass through
/// the end snapshot; returns how many changes came before it. Each change must be one the
/// view could make: a first placement at a free place, an update keeping id and place, a
/// completion of a placed item, and no new history number.
fn replay_through(
    start: &TypedItemsSnapshot,
    changes: &[TypedItemChange],
    end: &TypedItemsSnapshot,
) -> CaptureResult<usize> {
    if end.replay_epoch != start.replay_epoch {
        return Err(format!(
            "the history number moved from {} to {} during the capture",
            start.replay_epoch, end.replay_epoch
        )
        .into());
    }
    let mut view = start
        .items
        .iter()
        .map(|item| (item.order.get(), item.clone()))
        .collect::<BTreeMap<_, _>>();
    let mut reached = view.values().eq(end.items.iter()).then_some(0);
    for (index, change) in changes.iter().enumerate() {
        match change {
            TypedItemChange::Placed(item) => {
                if view.contains_key(&item.order.get())
                    || view.values().any(|placed| placed.id == item.id)
                {
                    return Err(format!("item {} was placed twice", item.id.as_str()).into());
                }
                view.insert(item.order.get(), item.clone());
            }
            TypedItemChange::Updated(item) => {
                let Some(placed) = view.get_mut(&item.order.get()) else {
                    return Err(
                        format!("item {} was updated before placement", item.id.as_str()).into(),
                    );
                };
                if placed.id != item.id {
                    return Err(format!(
                        "an update moved item {} to another place",
                        item.id.as_str()
                    )
                    .into());
                }
                *placed = item.clone();
            }
            TypedItemChange::Completed(id) => {
                if !view.values().any(|placed| placed.id == *id) {
                    return Err(
                        format!("item {} was completed before placement", id.as_str()).into(),
                    );
                }
            }
            TypedItemChange::Reset { replay_epoch } => {
                return Err(format!("the view was reset to history {replay_epoch}").into());
            }
        }
        if reached.is_none() && view.values().eq(end.items.iter()) {
            reached = Some(index + 1);
        }
    }
    reached.ok_or_else(|| "the drained changes never reach the hub's end snapshot".into())
}

fn change_item(change: &TypedItemChange) -> Option<&Item> {
    match change {
        TypedItemChange::Placed(item) | TypedItemChange::Updated(item) => Some(item),
        TypedItemChange::Completed(_) | TypedItemChange::Reset { .. } => None,
    }
}

/// The item reads back through the `Item` contract to the same value and the same bytes,
/// within one frame.
fn read_back(item: &Item) -> CaptureResult<()> {
    let encoded = serde_json::to_string(item)?;
    let read: Item = serde_json::from_str(&encoded)?;
    if read != *item || serde_json::to_string(&read)? != encoded {
        return Err(format!(
            "item {} does not read back through the Item contract",
            item.id.as_str()
        )
        .into());
    }
    if encoded.len() > ITEM_LIMIT_BYTES {
        return Err(format!(
            "item {} encodes to {} bytes",
            item.id.as_str(),
            encoded.len()
        )
        .into());
    }
    Ok(())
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

/// Whether the call completed with exactly the witness output, uncut.
fn completed_with(call: &ToolCall, stdout: &str) -> bool {
    matches!(&call.state, ToolState::Completed { output: Some(output), .. }
        if !output.is_cut() && output.text() == stdout)
}

/// Compare the items with witnesses this process takes itself, exactly.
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
    let calls = tool_calls(items).collect::<Vec<_>>();
    let shell_actions = calls
        .iter()
        .filter(|call| matches!(call.action, ToolAction::Shell { .. }))
        .count();
    let witness_call = calls.iter().find(|call| {
        matches!(&call.action, ToolAction::Shell { command, .. }
            if !command.is_cut() && command.text() == WITNESS_COMMAND)
    });
    let command_seen = witness_call.is_some();
    let output_seen = witness_call.is_some_and(|call| completed_with(call, &witness_stdout));
    let exit_code_seen = witness_call.is_some_and(|call| {
        matches!(&call.state, ToolState::Completed { exit_code: Some(code), .. }
            if Some(*code) == witness_exit)
    });
    let witness_path = scratch.join(WITNESS_FILE);
    let on_disk = std::fs::read_to_string(&witness_path).ok();
    let file_on_disk = on_disk.as_deref() == Some(WITNESS_CONTENT);
    let change_seen = calls.iter().any(|call| match &call.action {
        ToolAction::FileChange { changes, .. } => changes.iter().any(|change| {
            !change.path.is_cut()
                && Some(change.path.text()) == witness_path.to_str()
                && matches!(&change.diff, Some(FileDiff::Texts { new, .. })
                    if on_disk.as_deref() == Some(new.as_str()))
        }),
        _ => false,
    });
    // The control's witness call: seen, finished with the witness output, its input withheld.
    let withheld_call_seen = calls.iter().any(|call| {
        call.kind == ToolKind::Execute
            && call.action == ToolAction::NotReported
            && completed_with(call, &witness_stdout)
    });
    let checks = json!({
        "commandInItem": command_seen,
        "outputMatchesWitness": output_seen,
        "exitCodeMatchesWitness": exit_code_seen,
        "fileOnDisk": file_on_disk,
        "fileChangeMatchesDisk": change_seen,
        "withheldExecuteCallSeen": withheld_call_seen,
        "shellActions": shell_actions,
    });
    let positive = command_seen && output_seen && exit_code_seen && file_on_disk && change_seen;
    let control = withheld_call_seen && shell_actions == 0;
    json!({
        "kind": "typedTurnCapture",
        "dropInputControl": drop_input_control,
        "checks": checks,
        "witness": {
            "command": WITNESS_COMMAND,
            "stdout": witness_stdout,
            "exitCode": witness_exit,
            "path": witness_path,
        },
        "passed": if drop_input_control { control } else { positive },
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

#[cfg(test)]
#[path = "capture_typed_turns_test.rs"]
mod capture_judgement_test;
