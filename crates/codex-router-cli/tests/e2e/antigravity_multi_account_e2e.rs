//! Account operations use the compiled CLI. A separate signed test process
//! runs the debug Host's isolated provider API with real profile children.
use central_engine_test_support::reach::ReachTracker;
use codex_router_host::{
    CollaborationRuntime, CollaborationRuntimeInputs, ExternalProviderLaunchBinding,
    ExternalProviderStartup,
};
use collaboration_client::{
    CollaborationAccess, CollaborationClient, ConversationActor, ConversationClient,
    ConversationCreateInput, ConversationLoadInput, ConversationPromptInput,
};
use collaboration_protocol::{
    ConversationCreateOutcome, EndpointRef, MessageContent, MessageDelivery, MessageText,
    OperationId, RouterAccess, SessionRef,
};
use hegel::generators as gs;
use std::{
    fs,
    io::{Read, Write},
    os::unix::{fs::PermissionsExt, net::UnixListener},
    path::{Path, PathBuf},
    process::{Command, Output},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

const WAIT: Duration = Duration::from_secs(20);

struct Fixture {
    root: tempfile::TempDir,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::Builder::new()
            .prefix("sock-")
            .tempdir_in("/tmp")
            .unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        node_test_fixture::write_node_fixture(
            &root.path().join("agy"),
            acp_provider_adapters::ANTIGRAVITY_FIXTURE,
            &serde_json::Value::Null,
        )
        .unwrap();
        Self { root }
    }
    fn root(&self) -> &Path {
        self.root.path()
    }
    fn profile(&self, label: &str) -> PathBuf {
        self.root().join(label)
    }
    fn command(&self, verb: &str) -> Command {
        let path = std::env::join_paths(
            std::iter::once(self.root().to_owned())
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_codex-router"));
        cmd.env("PATH", path)
            .env("HOME", self.root())
            .env("OTEL_SDK_DISABLED", "true")
            .args(["account", "antigravity", verb, "--router-root"])
            .arg(self.root());
        cmd
    }
    fn invoke(&self, cmd: &mut Command, ok: bool) -> Output {
        let output = cmd.output().unwrap();
        for bytes in [&output.stdout, &output.stderr] {
            assert!(!String::from_utf8_lossy(bytes).contains("private-principal"));
        }
        assert_eq!(
            output.status.success(),
            ok,
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }
    fn add(&self, label: &str, name: &str, prefix: &str, quota: &str, ok: bool) {
        let home = self.profile(label);
        fs::create_dir(&home).unwrap();
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(home.join("principal"), name).unwrap();
        fs::write(home.join("next"), name).unwrap();
        fs::write(home.join("quota"), quota).unwrap();
        fs::write(home.join("prefix"), prefix).unwrap();
        self.invoke(
            self.command("add")
                .args(["--label", label, "--profile-home"])
                .arg(home),
            ok,
        );
    }
    fn account_id(&self, label: &str) -> uuid::Uuid {
        let rows: serde_json::Value =
            serde_json::from_slice(&self.invoke(self.command("list").arg("--json"), true).stdout)
                .unwrap();
        let row = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["label"] == label)
            .unwrap();
        uuid::Uuid::parse_str(row["account_id"].as_str().unwrap()).unwrap()
    }
    async fn assert_pin(&self, target: &SessionRef, id: uuid::Uuid) {
        use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
        let mut db = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(self.root().join("provider-operations.sqlite"))
                .read_only(true),
        )
        .await
        .unwrap();
        let pins: Vec<String> = sqlx::query_scalar(
            "SELECT antigravity_account_id FROM provider_session_records WHERE target_session_id=?",
        )
        .bind(String::from(target.session_id.clone()))
        .fetch_all(&mut db)
        .await
        .unwrap();
        assert_eq!(pins, [id.to_string()]);
        db.close().await.unwrap();
    }
    fn login(&self, name: &str, ok: bool) {
        fs::write(self.profile("first").join("next"), name).unwrap();
        self.invoke(self.command("login").args(["--label", "first"]), ok);
    }
    async fn start(&self) -> Host {
        use tokio::net::UnixListener;
        let socket = self.root().join("ready.sock");
        if socket.exists() {
            fs::remove_file(&socket).unwrap();
        }
        let ready = UnixListener::bind(socket).unwrap();
        let module = module_path!().split_once("::").unwrap().1;
        let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                &format!("{module}::isolated_provider_host"),
                "--nocapture",
            ])
            .env("ROUTER_PROFILE_FIXTURE_ROOT", self.root())
            .env("HOME", self.root())
            .kill_on_drop(true);
        for key in [
            "GOOGLE_API_KEY",
            "GEMINI_API_KEY",
            "ANTIGRAVITY_TEST",
            "GCLOUD_TEST",
            "CLOUDSDK_TEST",
            "AGY_TEST",
        ] {
            command.env(key, "must-not-leak");
        }
        let mut child = command.spawn().unwrap();
        let stream = tokio::select! {
            ready=ready.accept()=>ready.unwrap().0,
            ended=child.wait()=>panic!("signed Host exited before readiness: {ended:?}"),
        };
        let client = CollaborationClient::connect(self.root(), "isolated-profile", "1")
            .await
            .unwrap();
        let listing = client.list_endpoints().await.unwrap();
        let endpoint = listing
            .endpoints
            .into_iter()
            .find(|e| String::from(e.endpoint.endpoint_id.clone()) == "antigravity-local")
            .unwrap();
        assert!(!endpoint.channels.is_empty(), "{:?}", endpoint.availability);
        let caller = SessionRef {
            endpoint: EndpointRef {
                service_id: endpoint.endpoint.service_id.clone(),
                endpoint_id: "codex-local".to_owned().try_into().unwrap(),
            },
            session_id: "profile-caller".to_owned().try_into().unwrap(),
        };
        Host {
            child,
            _stream: stream,
            endpoint: endpoint.endpoint,
            caller,
            path: self.root().to_owned(),
        }
    }
}

#[tokio::test]
async fn isolated_provider_host() {
    let Some(root) = std::env::var_os("ROUTER_PROFILE_FIXTURE_ROOT").map(PathBuf::from) else {
        return;
    };
    let mut binding =
        ExternalProviderLaunchBinding::antigravity(root.join("agy"), vec!["acp".into()]).unwrap();
    binding.antigravity_root = Some(root.clone());
    let runtime = CollaborationRuntime::start_isolated_fixture_without_central_auth(
        CollaborationRuntimeInputs {
            mcp_stdio_bridge: None,
            directory: root.clone(),
            codex_home: root.clone(),
            backend_socket: root.join("backend.sock"),
            mcp_bind: ([127, 0, 0, 1], 0).into(),
            native_schema: None,
            owner_human_id: None,
            peer_registry_directory: None,
            remote_control_server_name: None,
        },
        vec![ExternalProviderStartup::Launch(Box::new(binding))],
    )
    .await
    .unwrap();
    let mut stop =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).unwrap();
    let _ready = tokio::net::UnixStream::connect(root.join("ready.sock"))
        .await
        .unwrap();
    stop.recv().await.unwrap();
    runtime.shutdown().await.unwrap();
}

struct Host {
    child: tokio::process::Child,
    _stream: tokio::net::UnixStream,
    endpoint: EndpointRef,
    caller: SessionRef,
    path: PathBuf,
}
impl Host {
    async fn connect(&self) -> ConversationClient {
        ConversationClient::connect(&CollaborationAccess::api(&self.path), &self.endpoint)
            .await
            .unwrap()
    }
    async fn create(&self) -> SessionRef {
        let input = ConversationCreateInput {
            session_kind: None,
            operation_id: OperationId::generate(),
            endpoint: self.endpoint.clone(),
            working_directory: self.path.clone(),
            access: RouterAccess::WriteRestricted,
            created_by: ConversationActor::Session(self.caller.clone()),
            approver: Some(ConversationActor::Session(self.caller.clone())),
            generation: None,
            model: None,
            mode: Some("auto".into()),
            effort: None,
            fast: None,
            fork: None,
            root_message_id: None,
            work_roots: Vec::new(),
            full_access_approval_id: None,
        };
        let ConversationCreateOutcome::Created { target, .. } =
            self.connect().await.create(input, WAIT).await.unwrap()
        else {
            panic!("expected settled creation")
        };
        target
    }
    async fn load(&self, target: &SessionRef) {
        self.connect()
            .await
            .load(
                ConversationLoadInput {
                    operation_id: Some(OperationId::generate()),
                    target: target.clone(),
                    working_directory: self.path.clone(),
                    requested_by: self.caller.clone().into(),
                    approver: Some(self.caller.clone().into()),
                    access: RouterAccess::WriteRestricted,
                    generation: None,
                },
                WAIT,
            )
            .await
            .unwrap();
    }
    async fn prompt(&self, target: &SessionRef, expected: bool) {
        let message = MessageContent::Agent {
            sender: self.caller.clone(),
            text: MessageText::try_from("fixture".to_owned()).unwrap(),
        };
        let answer = self
            .connect()
            .await
            .prompt(
                ConversationPromptInput {
                    operation_id: Some(OperationId::generate()),
                    target: target.clone(),
                    working_directory: None,
                    requested_by: ConversationActor::Session(self.caller.clone()),
                    approver: Some(self.caller.clone().into()),
                    message: serde_json::from_value(serde_json::to_value(message).unwrap())
                        .unwrap(),
                    effort: None,
                    generation: None,
                    delivery: MessageDelivery::Queue,
                },
                WAIT,
                CancellationToken::new(),
            )
            .await;
        assert_eq!(answer.is_ok(), expected, "{answer:?}");
        if !expected {
            let Err(collaboration_client::ConversationClientError::Client(
                collaboration_client::ClientError::Rejected {
                    data: Some(data), ..
                },
            )) = answer
            else {
                panic!("expected a typed refusal: {answer:?}")
            };
            assert_eq!(data["kind"], "authenticationRequired");
            assert_eq!(data["stage"], "validation");
            assert_eq!(data["effect"], "none");
        }
    }
    async fn stop(mut self) {
        let pid = rustix::process::Pid::from_raw(self.child.id().unwrap().cast_signed()).unwrap();
        rustix::process::kill_process(pid, rustix::process::Signal::TERM).unwrap();
        assert!(self.child.wait().await.unwrap().success());
    }
}

async fn orphan_trial(fixture: &Fixture, host: &Host, target: &SessionRef) {
    let home = fixture.profile("first");
    let socket = home.join("login.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let mut parent = fixture
        .command("login")
        .args(["--label", "first"])
        .spawn()
        .unwrap();
    let (mut writer, _) = listener.accept().unwrap();
    let mut byte = [0];
    writer.read_exact(&mut byte).unwrap();
    assert_eq!(byte, [b'R']);
    parent.kill().unwrap();
    assert!(!parent.wait().unwrap().success());
    fs::remove_file(socket).unwrap();
    let id = fixture.account_id("first");
    let file = codex_router_antigravity_pool::profile_lock::lock_file(fixture.root(), id).unwrap();
    assert_eq!(
        fs2::FileExt::try_lock_shared(&file).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "the surviving child must hold the writer lock"
    );
    let refused = fixture.invoke(fixture.command("login").args(["--label", "first"]), false);
    assert!(String::from_utf8_lossy(&refused.stderr).contains("already re-authenticating"));
    host.prompt(target, false).await;
    writer.write_all(b"go").unwrap();
    writer.shutdown(std::net::Shutdown::Write).unwrap();
    writer.read_to_end(&mut Vec::new()).unwrap();
    drop(writer);
    fs2::FileExt::lock_exclusive(&file).unwrap();
    drop(file);
    fixture.login("private-principal-a", true);
}

async fn history(orphan: bool, mismatch: bool, third: bool) {
    let fixture = Fixture::new();
    fixture.add("first", "private-principal-a", "1", "0.9", true);
    fixture.add("second", "private-principal-b", "2", "0.8", true);
    if third {
        fixture.add("third", "private-principal-c", "3", "0.1", true);
    }
    fixture.add("duplicate", "private-principal-a", "4", "1", false);
    let host = fixture.start().await;
    let first = host.create().await;
    assert!(String::from(first.session_id.clone()).contains("-100000000001"));
    let first_id = fixture.account_id("first");
    fixture.assert_pin(&first, first_id).await;
    if orphan {
        orphan_trial(&fixture, &host, &first).await;
    }
    if mismatch {
        fixture.login("private-principal-b", false);
        let before = fs::read(fixture.profile("first").join("calls")).unwrap();
        host.prompt(&first, false).await;
        assert_eq!(
            before,
            fs::read(fixture.profile("first").join("calls")).unwrap()
        );
        fixture.login("private-principal-a", true);
    }
    if orphan || mismatch {
        host.prompt(&first, true).await;
        let starts = fs::read_to_string(fixture.profile("first").join("starts")).unwrap();
        assert_eq!(
            starts.lines().count(),
            2,
            "a new child must serve the new revision"
        );
    }
    fs::write(fixture.profile("first").join("quota"), "0").unwrap();
    host.stop().await;
    let second_host = fixture.start().await;
    let second = second_host.create().await;
    assert!(String::from(second.session_id.clone()).contains("-200000000001"));
    fixture.assert_pin(&first, first_id).await;
    fixture
        .assert_pin(&second, fixture.account_id("second"))
        .await;
    second_host.load(&first).await;
    second_host.prompt(&first, true).await;
    second_host.prompt(&second, true).await;
    for label in ["first", "second"] {
        let calls = fs::read_to_string(fixture.profile(label).join("calls")).unwrap();
        assert_eq!(
            calls.lines().filter(|line| *line == "session/new").count(),
            1
        );
        assert_eq!(
            calls
                .lines()
                .filter(|line| *line == "session/prompt")
                .count(),
            1 + usize::from(label == "first" && (orphan || mismatch))
        );
    }
    second_host.stop().await;
}

#[tokio::test]
async fn live_login_child_excludes_second_writer_and_dispatch() {
    history(true, true, false).await;
}

#[path = "antigravity_profile_actions.rs"]
mod profile_actions;

#[tokio::test]
async fn merge_shared_checks_offline_state_and_profile_before_applying() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let f = Fixture::new();
    let home = f.profile("legacy");
    let data = home.join(".gemini/antigravity-cli");
    let shared = f.profile("shared");
    let backup = f.profile("backup");
    fs::create_dir_all(data.join("skills")).unwrap();
    let file = data.join("skills/example");
    fs::write(&file, "original").unwrap();
    let invoke = |args: &[&str], ok| {
        f.invoke(
            f.command("merge-shared")
                .arg("--profile-home")
                .arg(&home)
                .arg("--shared-dir")
                .arg(&shared)
                .arg("--backup-dir")
                .arg(&backup)
                .arg("--json")
                .args(args),
            ok,
        )
    };
    for args in [&["--label", "first"][..], &["--apply", "--dry-run"]] {
        invoke(args, false);
    }
    f.invoke(&mut f.command("merge-shared"), false);
    let preview: serde_json::Value = serde_json::from_slice(&invoke(&[], true).stdout).unwrap();
    assert_eq!(preview["mode"], "DryRun");
    assert!(!backup.exists() && !shared.exists());
    let db = f
        .root()
        .join("agent-communication/provider-operations.sqlite");
    fs::create_dir_all(db.parent().unwrap()).unwrap();
    fs::write(&db, "broken").unwrap();
    for mode in ["--dry-run", "--apply"] {
        let out = invoke(&[mode], false);
        assert!(String::from_utf8_lossy(&out.stderr).contains("Unreadable switch state"));
    }
    fs::remove_file(&db).unwrap();
    let mut conn = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&db)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    sqlx::query("CREATE TABLE provider_session_records(target_endpoint_id TEXT,switch_id TEXT,switch_phase TEXT,switch_payload_json TEXT)").execute(&mut conn).await.unwrap();
    sqlx::query(
        "INSERT INTO provider_session_records VALUES ('antigravity-local', NULL, 'moving', NULL)",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    for mode in ["--dry-run", "--apply"] {
        let out = invoke(&[mode], false);
        assert!(String::from_utf8_lossy(&out.stderr).contains("Outstanding Antigravity"));
    }
    sqlx::query("DELETE FROM provider_session_records")
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    let held = fs::File::open(&file).unwrap();
    let out = invoke(&["--apply"], false);
    assert!(String::from_utf8_lossy(&out.stderr).contains("Active holders"));
    drop(held);
    fs::create_dir_all(shared.join("skills")).unwrap();
    fs::write(shared.join("skills/example"), "collision").unwrap();
    let out = invoke(&["--apply"], false);
    assert!(String::from_utf8_lossy(&out.stderr).contains("skills/example"));
    assert!(!backup.exists());
    fs::remove_file(shared.join("skills/example")).unwrap();
    invoke(&["--apply"], true);
    assert!(data.join("skills").is_symlink());
    assert_eq!(
        fs::read(backup.join("raw/skills/example")).unwrap(),
        b"original"
    );
    assert_eq!(
        fs::read(shared.join("skills/example")).unwrap(),
        b"original"
    );
}
#[test]
fn merge_shared_accepts_agy_skills_before_and_after_enrollment() {
    use std::os::unix::fs::symlink;
    for relocated_source in [true, false] {
        let f = Fixture::new();
        let config = f.root().join(".gemini/config/skills");
        let shared = f.root().join(".gemini/antigravity-cli");
        fs::create_dir_all(&config).unwrap();
        let home = f.profile("first");
        let data = home.join(".gemini/antigravity-cli");
        let script = "skills/demo/scripts/run.sh";
        if relocated_source {
            fs::create_dir_all(data.join("conversations")).unwrap();
            fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
            fs::write(data.join("conversations/chat"), "original").unwrap();
            symlink(&config, data.join("skills")).unwrap();
            fs::write(home.join("principal"), "private-principal-a").unwrap();
            f.invoke(
                f.command("add")
                    .args(["--label", "first", "--profile-home"])
                    .arg(&home),
                true,
            );
            assert!(!data.join("conversations").is_symlink());
        } else {
            fs::create_dir_all(&shared).unwrap();
            symlink(&config, shared.join("skills")).unwrap();
            f.add("first", "private-principal-a", "1", "0.9", true);
            assert!(data.join("skills").is_symlink());
            fs::remove_file(data.join("skills")).unwrap();
            fs::create_dir_all(data.join("skills/demo/scripts")).unwrap();
            fs::write(data.join(script), "run").unwrap();
            fs::set_permissions(data.join(script), fs::Permissions::from_mode(0o755)).unwrap();
        }
        for mode in ["--dry-run", "--apply"] {
            f.invoke(
                f.command("merge-shared").args(["--label", "first", mode]),
                true,
            );
        }
        assert_eq!(
            shared.join("skills").canonicalize().unwrap(),
            config.canonicalize().unwrap()
        );
        if relocated_source {
            assert_eq!(
                fs::read(shared.join("conversations/chat")).unwrap(),
                b"original"
            );
        } else {
            assert_eq!(
                fs::read(config.join("demo/scripts/run.sh")).unwrap(),
                b"run"
            );
        }
    }
}
#[test]
fn enrollment_waits_for_legacy_profiles_without_trusting_foreign_links() {
    let f = Fixture::new();
    let prepare = |label: &str| {
        let home = f.profile(label);
        let data = home.join(".gemini/antigravity-cli");
        fs::create_dir_all(&data).unwrap();
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(home.join("principal"), label).unwrap();
        data
    };
    let enroll = |label: &str, ok| {
        f.invoke(
            f.command("add")
                .args(["--label", label, "--profile-home"])
                .arg(f.profile(label)),
            ok,
        )
    };
    let legacy = prepare("legacy");
    fs::write(legacy.join("history.jsonl"), "original\n").unwrap();
    enroll("legacy", true);
    let rogue = prepare("rogue");
    std::os::unix::fs::symlink(f.root(), rogue.join("plugin_data")).unwrap();
    let refused = enroll("rogue", false);
    assert!(String::from_utf8_lossy(&refused.stderr).contains("Conflicting symlink"));
    f.add("second", "second", "2", "0.5", true);
    let second = f.profile("second").join(".gemini/antigravity-cli");
    assert!(!second.exists() || fs::read_dir(&second).unwrap().next().is_none());
    f.invoke(
        f.command("merge-shared")
            .args(["--label", "legacy", "--apply"]),
        true,
    );
    f.add("third", "third", "3", "0.4", true);
    let third = f.profile("third").join(".gemini/antigravity-cli");
    let shared = f
        .root()
        .join(".gemini/antigravity-cli")
        .canonicalize()
        .unwrap();
    for name in [
        "conversations",
        "brain",
        "annotations",
        "implicit",
        "media_cas",
        "knowledge",
        "history.jsonl",
        "skills",
        "chapter_titles",
        "plugin_data",
    ] {
        assert_eq!(fs::read_link(third.join(name)).unwrap(), shared.join(name));
    }
}
#[test]
fn split_skills_allow_enrollment_but_block_both_merge_modes() {
    let f = Fixture::new();
    let home = f.profile("first");
    let data = home.join(".gemini/antigravity-cli");
    let config = f.root().join(".gemini/config/skills");
    let shared = f.root().join(".gemini/antigravity-cli/skills");
    for dir in [&data, &config, &shared] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(home.join("principal"), "private-principal-a").unwrap();
    fs::write(config.join("native"), "keep").unwrap();
    fs::write(shared.join("older"), "original").unwrap();
    std::os::unix::fs::symlink(&config, data.join("skills")).unwrap();
    f.invoke(
        f.command("add")
            .args(["--label", "first", "--profile-home"])
            .arg(&home),
        true,
    );
    for mode in ["--dry-run", "--apply"] {
        let out = f.invoke(
            f.command("merge-shared").args(["--label", "first", mode]),
            false,
        );
        assert_eq!(out.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&out.stderr).contains("Unmigrated entries"));
    }
    assert_eq!(fs::read_link(data.join("skills")).unwrap(), config);
    assert_eq!(fs::read(shared.join("older")).unwrap(), b"original");
    assert!(!data.join("conversations").exists());
}
#[test]
fn merge_shared_registered_target_and_lock() {
    let f = Fixture::new();
    f.add("first", "private-principal-a", "1", "0.9", true);
    let home = f.profile("first");
    let wrong = f.profile("wrong");
    for selector in [
        ("--label", Path::new("first")),
        ("--profile-home", home.as_path()),
    ] {
        for mode in ["--dry-run", "--apply"] {
            let out = f.invoke(
                f.command("merge-shared")
                    .arg(selector.0)
                    .arg(selector.1)
                    .arg("--shared-dir")
                    .arg(&wrong)
                    .arg(mode),
                false,
            );
            assert!(String::from_utf8_lossy(&out.stderr).contains("Host shared directory"));
            assert!(!wrong.exists());
        }
    }
    let lock =
        codex_router_antigravity_pool::profile_lock::lock_file(f.root(), f.account_id("first"))
            .unwrap();
    fs2::FileExt::try_lock_shared(&lock).unwrap();
    f.invoke(f.command("merge-shared").args(["--label", "first"]), false);
    drop(lock);
    f.invoke(f.command("merge-shared").args(["--label", "first"]), true);
}
