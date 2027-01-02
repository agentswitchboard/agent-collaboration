//! V10 case 1. Only the signed proxy uses the existing debug root. The Host,
//! Central, work directory, and audit file are private to this run.
use std::{
    fs::File,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    panic::AssertUnwindSafe,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use codex_router_host::ExternalProviderLaunchBinding;
use codex_router_secret_store::{SecretStore, file_backend::FileSecretStore, model::SecretKey};
use collaboration_client::ConversationOperationResult;
use collaboration_protocol::SessionRef;
use futures_util::FutureExt;
use jsonschema::{Keyword, ValidationError, Validator};
use router_clock::{RuntimeClock, SystemRuntimeClock, timeout};
use serde_json::{Value, json};
use switchboard_session_calls::{
    FollowFrame, FollowRequest, FollowStart, PageBody, PageRequest, PageResponse, PageSelector,
    ReadContractVersion, SessionPosition,
};
use switchboard_session_payloads::{AssistantBody, Item, ItemBody, SessionEventPayload};
use tokio::process::{Child, Command};

use super::{
    live_session::{close, create_live_session_with_model, prompt},
    read_client::{FollowStream, ticket_credential},
    stack::V10Stack,
};

const FIRST: &str = "V10_EXCHANGE_ONE";
const SECOND: &str = "V10_EXCHANGE_TWO";

fn required_path(name: &str) -> PathBuf {
    let path = PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("missing {name}")));
    assert!(
        path.is_absolute() && path.is_file(),
        "{name} must be an absolute file path"
    );
    path
}

struct DebugProxy {
    _lock: File,
    _run: tempfile::TempDir,
    child: Child,
    port: u16,
}

impl DebugProxy {
    fn spawn() -> (Self, ExternalProviderLaunchBinding) {
        let binary = required_path("V10_LIVE_CLAUDE_PROXY_BINARY");
        let sdk = required_path("V10_LIVE_CLAUDE_SDK_PATH");
        let executable = required_path("V10_LIVE_CLAUDE_EXECUTABLE");
        let port: u16 = std::env::var("V10_LIVE_CLAUDE_PROXY_PORT")
            .expect("missing V10_LIVE_CLAUDE_PROXY_PORT")
            .parse()
            .expect("valid port");
        assert!(
            !matches!(port, 0 | 8787 | 8788 | 19741..=19743 | 43127),
            "protected port"
        );
        let home = PathBuf::from(std::env::var_os("HOME").expect("home"));
        let root = std::env::var_os("V10_LIVE_CLAUDE_DEBUG_ROOT")
            .map_or_else(|| home.join(".codex-router-debug"), PathBuf::from);
        codex_native_integration::validate_debug_directory(&root, &home.join(".codex-router"))
            .expect("isolated root");
        let root = root.canonicalize().expect("existing debug root");
        let run = tempfile::Builder::new()
            .prefix("v10-live-")
            .tempdir_in("/tmp")
            .expect("audit root");
        let audit = run.path().canonicalize().expect("audit directory");
        assert!(!audit.starts_with(&root) && !root.starts_with(&audit));
        let lock_path = root.join("host.lock");
        let lock = File::options()
            .read(true)
            .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits().cast_signed())
            .open(&lock_path)
            .expect("existing debug lock");
        let meta = lock.metadata().expect("debug lock metadata");
        assert!(
            meta.is_file()
                && meta.uid() == rustix::process::geteuid().as_raw()
                && meta.mode() & 0o7777 == 0o600
                && meta.nlink() == 1
                && lock_path.canonicalize().expect("lock path") == lock_path
        );
        lock.try_lock().expect("debug root is busy");
        let secrets = root.join("secrets");
        let db = root.join("provider-proxy.sqlite");
        // The database may be linked outside the debug root, but never into production.
        codex_native_integration::validate_debug_directory(&db, &home.join(".codex-router"))
            .expect("isolated debug database");
        let token = FileSecretStore::open_read_only(secrets.clone())
            .expect("read-only store")
            .read_secret(&SecretKey::new("local_router_token").expect("token key"))
            .expect("debug token");
        assert!(!token.expose_secret().is_empty());
        let mut provider = ExternalProviderLaunchBinding::claude("node".into(), Vec::new())
            .expect("Claude binding");
        // Startup resolves the global Claude from PATH before launching the SDK.
        // Give just this provider the requested executable under that canonical name.
        let selected = executable.canonicalize().expect("Claude CLI");
        assert!(selected.metadata().expect("executable metadata").mode() & 0o111 != 0);
        std::os::unix::fs::symlink(&selected, audit.join("claude"))
            .expect("private Claude binding");
        let inherited = std::env::var_os("PATH").expect("provider search path");
        let path = std::env::join_paths(
            std::iter::once(audit.clone()).chain(std::env::split_paths(&inherited)),
        )
        .expect("search path");
        provider.launch.environment = vec![
            (
                "SWITCHBOARD_CLAUDE_SDK_PATH".into(),
                sdk.to_str().expect("SDK path").to_owned(),
            ),
            ("PATH".into(), path.into_string().expect("UTF-8 PATH")),
            (
                "CLAUDE_CODE_EXECUTABLE".into(),
                executable.to_str().expect("CLI path").to_owned(),
            ),
            (
                "ANTHROPIC_BASE_URL".into(),
                format!("http://127.0.0.1:{port}/anthropic"),
            ),
            (
                "ANTHROPIC_AUTH_TOKEN".into(),
                token.expose_secret().to_owned(),
            ),
        ];
        drop(std::net::TcpListener::bind(("127.0.0.1", port)).expect("free loopback port"));
        let child = Command::new(binary)
            .args([
                "serve",
                "--require-debug-isolation",
                "--port",
                &port.to_string(),
                "--state-db",
            ])
            .arg(db)
            .arg("--secret-root")
            .arg(secrets)
            .arg("--audit-file")
            .arg(audit.join("router-audit.jsonl"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("launch signed debug proxy");
        (
            Self {
                _lock: lock,
                _run: run,
                child,
                port,
            },
            provider,
        )
    }

    async fn ready(&mut self, clock: &dyn RuntimeClock) {
        timeout(clock, Duration::from_secs(20), async {
            loop {
                if let Some(status) = self.child.try_wait().expect("proxy state") {
                    panic!("debug proxy exited before readiness: {status}");
                }
                if tokio::net::TcpStream::connect(("127.0.0.1", self.port))
                    .await
                    .is_ok()
                {
                    return;
                }
                clock.sleep_for(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("debug proxy readiness deadline");
    }
}

struct Utf8Limit(u64);

impl<'a> Keyword<'a> for Utf8Limit {
    fn validate(&self, value: &'a Value) -> Result<(), ValidationError<'a>> {
        if self.is_valid(value) {
            Ok(())
        } else {
            Err(ValidationError::custom("UTF-8 byte limit exceeded"))
        }
    }
    fn is_valid(&self, value: &Value) -> bool {
        value
            .as_str()
            .is_none_or(|s| u64::try_from(s.len()).is_ok_and(|n| n <= self.0))
    }
}

fn published(schema: &str) -> Validator {
    let document: Value = serde_json::from_str(schema).expect("published JSON schema");
    jsonschema::options()
        .with_keyword("x-maxUtf8Bytes", |_, limit, _| {
            Ok(Box::new(Utf8Limit(limit.as_u64().ok_or_else(|| {
                ValidationError::custom("expected byte count")
            })?)))
        })
        .build(&document)
        .expect("published validator")
}

pub(super) fn checked_follow(frame: &Value) -> FollowFrame {
    static SCHEMA: std::sync::OnceLock<Validator> = std::sync::OnceLock::new();
    let validator = SCHEMA.get_or_init(|| {
        published(include_str!(
            "../../../../switchboard-session-payloads/contracts/FollowFrame.schema.json"
        ))
    });
    assert!(validator.is_valid(frame), "invalid FollowFrame");
    serde_json::from_value(frame.clone()).expect("typed follow")
}

pub(super) fn checked_page(value: Value) -> PageBody {
    static SCHEMA: std::sync::OnceLock<Validator> = std::sync::OnceLock::new();
    let validator = SCHEMA.get_or_init(|| {
        published(include_str!(
            "../../../../switchboard-session-payloads/contracts/PageResponse.schema.json"
        ))
    });
    assert!(validator.is_valid(&value), "invalid PageResponse");
    let PageResponse::Ok { body, .. } = serde_json::from_value(value).expect("typed page") else {
        panic!("page refused")
    };
    body
}

fn answers(item: &Item, word: &str) -> bool {
    matches!(
        &item.body,
        ItemBody::Assistant { body: AssistantBody::Message { text }, .. } if text.text().trim() == word
    )
}

fn one_reply<'a>(items: &'a [Item], word: &str) -> &'a Item {
    let mut replies = items.iter().filter(|item| answers(item, word));
    let reply = replies.next().expect("missing assistant reply");
    assert!(replies.next().is_none(), "duplicate assistant reply");
    let id = uuid::Uuid::parse_str(reply.id.as_str()).expect("item UUID");
    assert_eq!(id.get_version(), Some(uuid::Version::SortRand));
    assert_eq!(id.get_variant(), uuid::Variant::RFC4122);
    assert_eq!(id.to_string(), reply.id.as_str());
    reply
}

async fn next_frame(stream: &mut FollowStream) -> FollowFrame {
    let message = stream
        .next_message()
        .await
        .expect("read event")
        .expect("follow ended early");
    assert_eq!(
        message["method"],
        "notifications/switchboard/session_follow_frame"
    );
    checked_follow(&message["params"]["frame"])
}

async fn prompt_second_exchange_from_cli(binary: &Path, stack: &V10Stack, target: &SessionRef) {
    const OPERATION: &str = "019f0000-0000-7000-8000-00000000e103";
    let output = Command::new(binary)
        .args(["conversation", "prompt", "--to"])
        .arg(serde_json::to_string(target).expect("target session"))
        .arg("--from")
        .arg(serde_json::to_string(&stack.session).expect("seeded sender"))
        .args([
            "--operation-id",
            OPERATION,
            "--text",
            "Reply with the exact word V10_EXCHANGE_TWO and nothing else.",
            "--timeout-seconds",
            "120",
            "--json",
            "--service-directory",
        ])
        .arg(stack.collaboration_directory())
        .env_remove("CODEX_THREAD_ID")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CURSOR_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env_remove("SWITCHBOARD_SESSION_ID")
        .env_remove("SWITCHBOARD_MCP_BEARER_TOKEN")
        .kill_on_drop(true)
        .output()
        .await
        .expect("launch signed agent-collaboration");

    // The CLI announces the operation before it writes its outcome. Even pending exits 0.
    let stdout = std::str::from_utf8(&output.stdout).expect("UTF-8 CLI output");
    let outcome = stdout.lines().next_back().unwrap_or_default();
    if output.status.code() != Some(0) {
        let record = serde_json::from_str::<Value>(outcome).unwrap_or_default();
        let error = &record["error"];
        panic!(
            "conversation prompt failed ({}): {} {}",
            output.status,
            error["kind"].as_str().unwrap_or("CLI error"),
            error["message"].as_str().unwrap_or("no JSON diagnostic")
        );
    }
    let ConversationOperationResult::Completed {
        target: completed_target,
        operation_id,
        ..
    } = serde_json::from_str(outcome).expect("CLI prompt outcome")
    else {
        panic!("CLI prompt did not complete")
    };
    assert_eq!(&completed_target, target);
    assert_eq!(operation_id.expect("CLI operation id").as_str(), OPERATION);
}

async fn exchanges(stack: &V10Stack, target: &SessionRef, ticket: &str, cli: &Path) -> Value {
    let session_id = String::from(target.session_id.clone());
    let address = stack.address_of(&session_id);
    let page_request = json!(PageRequest {
        side_lease_id: None,
        address: address.clone(),
        read_version: ReadContractVersion::SERVED,
        selector: PageSelector::Newest,
        limit: 64.try_into().expect("limit"),
        max_bytes: (512_u32 * 1024).try_into().expect("bytes")
    });
    let page = async || {
        checked_page(
            stack
                .reader
                .call("session_read_page", &page_request, Some(ticket))
                .await
                .expect("page")
                .structured(),
        )
    };
    prompt(
        stack,
        target,
        "019f0000-0000-7000-8000-00000000e102",
        "Reply with the exact word V10_EXCHANGE_ONE and nothing else.",
    )
    .await;
    // A prompt settlement may precede publication. Wait on the missing event
    // instead of repeatedly taking fresh page pins.
    let mut initial = page().await;
    if !initial.items.iter().any(|item| answers(item, FIRST)) {
        let drain = json!(FollowRequest {
            side_lease_id: None,
            address: address.clone(),
            read_version: ReadContractVersion::SERVED,
            start: FollowStart::AfterPage {
                history_id: initial.history_id.clone(),
                as_of: initial.as_of
            },
            max_bytes: (1_u32 << 20).try_into().expect("budget"),
        });
        let mut stream = stack
            .reader
            .open_follow(&drain, ticket)
            .await
            .expect("wait for publication");
        loop {
            match next_frame(&mut stream).await {
                FollowFrame::Event { record, .. } => {
                    if let SessionEventPayload::Item { item } = record.payload
                        && answers(&item, FIRST)
                    {
                        break;
                    }
                }
                FollowFrame::Baseline { .. } | FollowFrame::End { .. } => {
                    panic!("lost first exchange")
                }
                _ => {}
            }
        }
        initial = page().await;
    }
    let first = one_reply(&initial.items, FIRST);
    let follow = json!(FollowRequest {
        side_lease_id: None,
        address,
        read_version: ReadContractVersion::SERVED,
        start: FollowStart::BaselineAsOf { as_of: None },
        max_bytes: (1_u32 << 20).try_into().expect("budget")
    });
    let mut stream = stack
        .reader
        .open_follow(&follow, ticket)
        .await
        .expect("live follow");
    let FollowFrame::Baseline {
        history_id,
        as_of,
        items,
        ..
    } = next_frame(&mut stream).await
    else {
        panic!("expected one baseline")
    };
    assert_eq!(history_id, initial.history_id);
    assert!(as_of.get() >= initial.as_of.get());
    assert_eq!(one_reply(&items, FIRST), first);
    assert!(!items.iter().any(|item| answers(item, SECOND)));
    prompt_second_exchange_from_cli(cli, stack, target).await;
    let mut last = as_of.get();
    let second = loop {
        match next_frame(&mut stream).await {
            FollowFrame::Event {
                position:
                    SessionPosition::SavedHistory {
                        history_id: current,
                        event,
                    },
                record,
                ..
            } => {
                assert_eq!(current, history_id);
                assert!(event.get() > last);
                last = event.get();
                if let SessionEventPayload::Item { item } = record.payload {
                    assert!(
                        item.id != first.id && !answers(&item, FIRST),
                        "first reply was replayed"
                    );
                    if answers(&item, SECOND) {
                        break item;
                    }
                }
            }
            FollowFrame::OpenText { item_id, .. } | FollowFrame::TextAddition { item_id, .. } => {
                assert_ne!(item_id, first.id)
            }
            FollowFrame::WaitingListChanged { .. } => {}
            FollowFrame::Baseline { .. } => panic!("duplicate baseline"),
            FollowFrame::End { .. } | FollowFrame::Event { .. } => panic!("lost durable follow"),
        }
    };
    drop(stream);
    let final_page = page().await;
    assert_eq!(final_page.history_id, history_id);
    assert!(final_page.as_of.get() >= last);
    assert_eq!(one_reply(&final_page.items, FIRST), first);
    assert_eq!(one_reply(&final_page.items, SECOND), second.as_ref());
    assert!(first.id != second.id && first.order < second.order);
    json!({"sessionId":session_id,"historyId":history_id,"baselineAsOf":as_of,
      "exchange1ItemId":first.id,"exchange2Entry":"cli","exchange2ItemId":second.id,
      "exchange2EventNumber":last,"pageItemCount":final_page.items.len()})
}

#[tokio::test]
#[ignore = "live Claude Haiku V10 Case 1 gate; requires signed debug codex-router proxy + ~/.codex-router-debug OAuth"]
async fn a_real_claude_haiku_session_streams_two_exchanges_across_baseline_and_page() {
    let cli = required_path("V10_LIVE_AGENT_COLLABORATION_BINARY");
    let model = std::env::var("V10_LIVE_CLAUDE_MODEL").unwrap_or_else(|_| "haiku".to_owned());
    assert!(
        model.to_ascii_lowercase().contains("haiku"),
        "expected a Haiku model"
    );
    let clock = Arc::new(SystemRuntimeClock::new());
    let (mut proxy, provider) = DebugProxy::spawn();
    let result = AssertUnwindSafe(async {
        proxy.ready(clock.as_ref()).await;
        let mut stack = timeout(
            clock.as_ref(),
            Duration::from_secs(60),
            V10Stack::start_real_provider(clock.clone(), provider),
        )
        .await
        .expect("Host startup deadline");
        let outcome = AssertUnwindSafe(timeout(clock.as_ref(), Duration::from_secs(180), async {
            let ticket = ticket_credential(&stack.owner_ticket().await);
            assert_eq!(
                stack.inspect_when_ready(&ticket).await.structured()["kind"],
                "ok"
            );
            let target = create_live_session_with_model(
                &stack,
                "019f0000-0000-7000-8000-00000000e101",
                Some(model),
            )
            .await;
            let receipt = exchanges(&stack, &target, &ticket, &cli).await;
            close(&stack, &target, "019f0000-0000-7000-8000-00000000e104").await;
            receipt
        }))
        .catch_unwind()
        .await;
        stack.stop().await;
        stack.central.close().await.expect("Central stops");
        outcome
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            .expect("live exchange deadline")
    })
    .catch_unwind()
    .await;
    let stopped = proxy.child.try_wait().expect("proxy status");
    if stopped.is_none() {
        proxy.child.kill().await.expect("kill and reap debug proxy");
    }
    let receipt = result.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    assert!(stopped.is_none(), "proxy exited during the exchange");
    eprintln!("{receipt}");
}
