//! The whole way of T-0252: a real Host, enrolled with a real Central, starts the installed
//! Claude and the installed Codex through `conversation_create`. The person's own settings hold
//! the plain set of the Router's tools with this Host's address. Only the model is a stand-in.
//!
//! Three things differ from an installed Router. The Host runs inside this process, because the
//! whole Host program seals session secrets with a key in the login Keychain. This test starts
//! Codex's app server with the arguments that the Host gives it. And both programs get an
//! environment of their own instead of the Host's.
mod codex_prompts;
pub(crate) mod connection_guard;
mod tools_by_descent;

use std::{
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use codex_router_host::{
    BackendSchemaEvidence, CollaborationRuntime, CollaborationRuntimeInputs,
    ExternalProviderLaunchBinding, ExternalProviderStartup, McpStdioBridge, MessageSystemTestStart,
};
use codex_router_secret_store::data_key_custody::KeychainDataKeyCustody;
use codex_router_test_support::stand_in_model::{LIST_CODEX_TOOLS, StandInModel};
use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_client::{
    CollaborationAccess, ConversationClient, ConversationClientError, ConversationCreateInput,
    ConversationLoadInput, ConversationOperationResult, ConversationPromptInput,
    PublicPromptContent,
};
use collaboration_protocol::{
    ConversationCreateOutcome, EndpointRef, OperationId, RouterAccess, SessionRef,
};
use interactive_session_token_file::InteractiveSessionTokenFiles;
use router_clock::{ManualClock, RuntimeClock, SystemRuntimeClock, timeout};
use serde_json::{Value, json};
use switchboard_harness_baseline::RouterTools;
use switchboard_harness_setup::PersonalSettings;
use switchboard_session_registration::{InteractiveAdmissionInput, InteractiveAdmissionOutcome};
use switchboard_ticket_authority::LocalOwnerProofAuthority;
use tokio::process::{Child, Command};
use tokio_util::sync::CancellationToken;

use self::connection_guard::ConnectionGuard;
use super::stack::{
    FixtureSessionKey, central_with_ticket_key, enroll_mac, loopback_link,
    observed_message_system_fixture, private_directory,
};

const LEAD: &str = "019f0000-0000-7000-8000-000000002521";
/// The installed programs load themselves within this, or something is stuck.
const STEP: Duration = Duration::from_secs(90);

/// Whether the Host knows the person's settings. Without them it starts both programs as before
/// the change.
#[derive(Clone, Copy, Eq, PartialEq)]
enum PlainSet {
    LeftOut,
    Kept,
}

fn declared(name: &str) -> PathBuf {
    let path = PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("set {name}")));
    assert!(path.is_absolute(), "{name} is an absolute path");
    path
}

pub(crate) fn installed(program: &str) -> PathBuf {
    let path = std::env::var_os("PATH").expect("search path");
    std::env::split_paths(&path)
        .map(|folder| folder.join(program))
        .find(|file| file.is_file())
        .unwrap_or_else(|| panic!("{program} is not installed, so nothing is shown about it"))
}

fn text(path: &Path) -> String {
    path.to_str().expect("UTF-8 path").to_owned()
}

/// The person's folder: the settings of both programs hold our three plain servers, as
/// `codex-router` users have them, at the address of the Host under test.
fn write_personal_settings(home: &Path, router: &str, model: &str) {
    let url = |tools: RouterTools| {
        let path = tools.session_server().trim_start_matches("router-");
        format!("{router}/mcp/{path}")
    };
    let servers: serde_json::Map<_, _> = RouterTools::ALL
        .into_iter()
        .map(|tools| {
            let server = json!({"type": "http", "url": url(tools)});
            (tools.plain_server().to_owned(), server)
        })
        .collect();
    std::fs::write(
        home.join(".claude.json"),
        json!({"mcpServers": servers}).to_string(),
    )
    .expect("Claude's settings");
    // The safety check of the auto mode runs at Anthropic, so no stand-in can give it. The
    // person has allowed the tools that are called here, and nothing else.
    let allowed = [
        "mcp__router-session__endpoints_list",
        "mcp__router-session__conversation_create",
        "mcp__agent-router-coordination__message_inbox",
    ];
    std::fs::write(
        private_directory(&home.join(".claude")).join("settings.json"),
        json!({"permissions": {"allow": allowed}}).to_string(),
    )
    .expect("the tools that the person allows");
    let mut codex = format!(
        "model = \"gpt-5.6-sol\"\nmodel_provider = \"standin\"\n[model_providers.standin]\nname = \"standin\"\nbase_url = \"{model}/v1\"\nwire_api = \"responses\"\nrequires_openai_auth = false\n"
    );
    for tools in RouterTools::ALL {
        codex += &format!(
            "[mcp_servers.{}]\nurl = \"{}\"\ndefault_tools_approval_mode = \"auto\"\n",
            tools.plain_server(),
            url(tools)
        );
    }
    std::fs::write(home.join(".codex/config.toml"), codex).expect("Codex's settings");
}

/// The surroundings of both programs: nothing of this process's own.
pub(crate) fn surroundings(home: &Path) -> Vec<(String, String)> {
    let folders = [installed("node"), installed("claude"), installed("codex")];
    let own = folders.iter().filter_map(|program| program.parent());
    let path = std::env::join_paths(own.chain([Path::new("/usr/bin"), Path::new("/bin")]))
        .expect("search path");
    vec![
        ("HOME".to_owned(), text(home)),
        ("PATH".to_owned(), text(Path::new(&path))),
        ("TERM".to_owned(), "dumb".to_owned()),
        ("CODEX_HOME".to_owned(), text(&home.join(".codex"))),
    ]
}

fn claude_binding(home: &Path, model: &str, plain_set: PlainSet) -> ExternalProviderLaunchBinding {
    let mut binding =
        ExternalProviderLaunchBinding::claude(installed("claude-agent-acp"), Vec::new())
            .expect("Claude binding");
    binding.launch.env_policy = acp_client_runtime::LaunchEnvPolicy::ClearAndAllowlist;
    binding.launch.environment = surroundings(home);
    // As the Host does for its proxy; Claude lists every tool where nothing is searched for.
    for (name, value) in [
        ("ANTHROPIC_BASE_URL", model),
        ("ANTHROPIC_AUTH_TOKEN", "stand-in-key"),
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
        ("ENABLE_TOOL_SEARCH", "false"),
    ] {
        let environment = &mut binding.launch.environment;
        environment.push((name.to_owned(), value.to_owned()));
    }
    binding.personal_settings = (plain_set == PlainSet::LeftOut)
        .then(|| Arc::new(PersonalSettings::in_home(home.to_owned())));
    binding
}

/// Which programs the Host starts, besides Codex.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Started {
    Claude,
    ClaudeAndAntigravity,
}

fn ready_at() -> collaboration_protocol::ObservationTimestamp {
    "2026-12-27T00:00:00Z"
        .to_owned()
        .try_into()
        .expect("backend timestamp")
}

/// Codex passes on what the bridges write to their stderr.
const CODEX_LOG: &str = "warn,codex_mcp=info,codex_rmcp_client=info";

/// The name of the test that runs, for the files that it leaves to its reader.
fn case() -> String {
    let thread = std::thread::current();
    let name = thread.name().unwrap_or_default();
    name.rsplit("::").next().unwrap_or_default().to_owned()
}

/// A program that fails says why there. Each start adds to the file.
fn kept_stderr(program: &str) -> std::fs::File {
    let file = declared("WHOLE_WAY_OUTPUT").join(format!("{}.{program}.stderr", case()));
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .expect("the program's stderr is kept")
}

/// Codex's app server with the arguments that the Host gives it.
fn app_server(program: &Path, home: &Path, work: &Path, socket: &Path) -> Child {
    let mut arguments = Vec::new();
    for setting in codex_native_integration::router_permission_profile_overrides() {
        arguments.extend(["-c".to_owned(), setting]);
    }
    arguments.extend(["app-server".to_owned(), "--listen".to_owned()]);
    arguments.push(format!("unix://{}", socket.display()));
    Command::new(program)
        .args(arguments)
        .env_clear()
        .envs(surroundings(home))
        .env("CODEX_INTERNAL_APP_SERVER_REMOTE_CONTROL_DISABLED", "1")
        .current_dir(work)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .env("RUST_LOG", CODEX_LOG)
        .stderr(kept_stderr("codex"))
        .kill_on_drop(true)
        .spawn()
        .expect("installed Codex starts")
}

struct InstalledCodex {
    program: PathBuf,
    home: PathBuf,
    socket: PathBuf,
    identity: codex_native_integration::ExecutableIdentity,
    export: Arc<codex_native_integration::NativeSchemaExport>,
    server: Child,
}
impl InstalledCodex {
    async fn listens(&self, clock: &dyn RuntimeClock) {
        timeout(clock, STEP, async {
            while tokio::net::UnixStream::connect(&self.socket).await.is_err() {
                clock.sleep_for(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("Codex listens");
    }

    async fn serve(&self, runtime: &mut CollaborationRuntime) {
        runtime
            .backend_ready(
                ready_at(),
                Some(BackendSchemaEvidence {
                    running_executable: &self.identity,
                    export: &self.export,
                }),
            )
            .await
            .expect("Codex is served");
    }
}

struct WholeWay {
    central: collaboration_central_tokio::test_support::MachineLinkFixture,
    runtime: CollaborationRuntime,
    model: StandInModel,
    guard: ConnectionGuard,
    clock: Arc<dyn RuntimeClock>,
    lead: SessionRef,
    access: CollaborationAccess,
    work: PathBuf,
    home: PathBuf,
    service: PathBuf,
    router_port: u16,
    codex: InstalledCodex,
    _root: tempfile::TempDir,
}

/// What one program was offered of the Router's tools, and what its calls gave back.
struct Turn {
    servers: Vec<String>,
    results: Vec<String>,
}

impl WholeWay {
    async fn start(plain_set: PlainSet) -> Self {
        let bridge = declared("CODEX_ROUTER_BINARY");
        Self::start_with(plain_set, bridge, Started::Claude).await
    }

    /// `bridge` is the program that Codex starts for each of the Router's servers. Antigravity gets
    /// it too, for a version of it that takes no servers over HTTP.
    async fn start_with(plain_set: PlainSet, bridge: PathBuf, started: Started) -> Self {
        let clock: Arc<dyn RuntimeClock> = Arc::new(SystemRuntimeClock::new());
        let central_clock = Arc::new(ManualClock::new(clock.utc_now()));
        let central = central_with_ticket_key(central_clock.clone()).await;
        let root = tempfile::Builder::new()
            .prefix("whole-")
            .tempdir_in("/tmp")
            .expect("short root for sockets");
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
            .expect("private root");
        let base = root.path().canonicalize().expect("root");
        let (enrolled, _) = enroll_mac(&central, &base, central_clock, None).await;
        let router_root = enrolled.root().to_owned();
        let service = private_directory(&router_root.join("c"));
        let work = private_directory(&base.join("work"));
        let home = private_directory(&base.join("home"));
        let codex_home = private_directory(&home.join(".codex"));
        let mcp_bind = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|reservation| reservation.local_addr())
            .expect("the Host's port");
        let model = StandInModel::start().await;
        write_personal_settings(&home, &format!("http://{mcp_bind}"), &model.origin());
        let guard = ConnectionGuard::start();

        // Codex's server, on the person's settings.
        let backend_socket = base.join("b.sock");
        let program = installed("codex").canonicalize().expect("installed Codex");
        let server = app_server(&program, &home, &work, &backend_socket);
        let identity = codex_native_integration::executable_identity(&program)
            .await
            .expect("Codex's identity");
        let export = Arc::new(
            codex_native_integration::NativeSchemaExport::generate(&identity, &base.join("schema"))
                .await
                .expect("Codex's own schema"),
        );
        let codex = InstalledCodex {
            program,
            home: home.clone(),
            socket: backend_socket.clone(),
            identity,
            export: export.clone(),
            server,
        };
        codex.listens(clock.as_ref()).await;

        // The switch of this test: a Host that sees other settings than Codex does knows
        // nothing of the plain set there.
        let known_codex_home = match plain_set {
            PlainSet::LeftOut => codex_home,
            PlainSet::Kept => private_directory(&base.join("empty")),
        };
        let bridge = McpStdioBridge {
            executable: bridge,
            arguments: vec!["mcp-stdio-bridge".to_owned()],
        };
        let mut providers = vec![claude_binding(&home, &model.origin(), plain_set)];
        if started == Started::ClaudeAndAntigravity {
            let antigravity = tools_by_descent::antigravity_binding(
                &router_root,
                &home,
                &work,
                &format!("http://{mcp_bind}"),
                &model.origin(),
            )
            .await;
            providers.push(antigravity.with_mcp_stdio_bridge(bridge.clone()));
        }
        let mut runtime =
            CollaborationRuntime::runtime_test_start_with_authenticated_message_system(
                CollaborationRuntimeInputs {
                    directory: service.clone(),
                    codex_home: known_codex_home,
                    backend_socket,
                    mcp_bind,
                    native_schema: Some(export.clone()),
                    peer_registry_directory: Some(router_root.join("peers")),
                    remote_control_server_name: None,
                    owner_human_id: None,
                    mcp_stdio_bridge: Some(bridge),
                },
                providers
                    .into_iter()
                    .map(ExternalProviderStartup::Launch)
                    .collect(),
                MessageSystemTestStart {
                    router_root: router_root.clone(),
                    message_system: observed_message_system_fixture(
                        Arc::new(enrolled),
                        loopback_link(&central),
                        clock.clone(),
                        tokio::sync::watch::channel(false).0,
                    ),
                    local_owner_proofs: LocalOwnerProofAuthority::new(
                        rustix::process::geteuid().as_raw(),
                    )
                    .expect("owner proof authority")
                    .verifier(),
                    tailscale: None,
                    session_key_custody: Some(KeychainDataKeyCustody::with_keychain(
                        router_root.join("secrets"),
                        Arc::new(FixtureSessionKey),
                    )),
                },
                clock.clone(),
            )
            .await
            .expect("enrolled Host");
        codex.serve(&mut runtime).await;
        let lead = admitted_lead(&central, &runtime).await;
        let token = InteractiveSessionTokenFiles::new(&router_root)
            .read(LEAD)
            .expect("the Lead's token file")
            .expect("the Lead's token");
        Self {
            central,
            runtime,
            model,
            guard,
            clock,
            lead,
            access: CollaborationAccess::api_with_bearer_token(&service, token),
            work,
            home,
            service,
            router_port: mcp_bind.port(),
            codex,
            _root: root,
        }
    }

    fn endpoint(&self, program: &str) -> EndpointRef {
        EndpointRef {
            service_id: self.runtime.service_id().clone(),
            endpoint_id: format!("{program}-local").try_into().expect("endpoint"),
        }
    }

    /// `conversation_create` of the Host's own tool server, called by the Lead.
    async fn create(&self, program: &str) -> SessionRef {
        match self.try_create(program).await {
            Ok(ConversationCreateOutcome::Created { target, .. }) => target,
            other => panic!("{program} did not start: {other:?}"),
        }
    }

    async fn try_create(
        &self,
        program: &str,
    ) -> Result<ConversationCreateOutcome, ConversationClientError> {
        let is_codex = program == "codex";
        let endpoint = self.endpoint(program);
        let input = ConversationCreateInput {
            operation_id: OperationId::generate(),
            endpoint: endpoint.clone(),
            working_directory: self.work.clone(),
            access: RouterAccess::WorkspaceWrite,
            created_by: self.lead.clone().into(),
            approver: None,
            generation: None,
            model: is_codex.then(|| "gpt-5.6-sol".to_owned()),
            mode: (!is_codex).then(|| "auto".to_owned()),
            effort: is_codex.then(|| "medium".to_owned()),
            fast: None,
            fork: None,
            root_message_id: None,
            work_roots: Vec::new(),
            full_access_approval_id: None,
        };
        let create = async {
            ConversationClient::connect(&self.access, &endpoint)
                .await
                .expect("endpoint is served")
                .create(input, STEP)
                .await
        };
        self.guard.during(create).await
    }

    /// Codex's server ends and another one starts, which has no thread loaded.
    async fn codex_starts_again(&mut self) {
        self.runtime
            .backend_unavailable(
                ready_at(),
                "it ended".to_owned().try_into().expect("reason"),
            )
            .expect("the Host knows that Codex ended");
        self.codex.server.kill().await.expect("Codex ends");
        std::fs::remove_file(&self.codex.socket).expect("its socket");
        self.codex.server = app_server(
            &self.codex.program,
            &self.codex.home,
            &self.work,
            &self.codex.socket,
        );
        self.codex.listens(self.clock.as_ref()).await;
        self.codex.serve(&mut self.runtime).await;
    }

    /// `conversation load`, asked for by the Lead.
    async fn load(&self, target: &SessionRef) {
        let input = ConversationLoadInput {
            operation_id: None,
            target: target.clone(),
            working_directory: self.work.clone(),
            requested_by: self.lead.clone().into(),
            approver: None,
            access: RouterAccess::WorkspaceWrite,
            generation: None,
        };
        let load = async {
            ConversationClient::connect(&self.access, &target.endpoint)
                .await
                .expect("endpoint is served")
                .load(input, STEP)
                .await
        };
        let loaded = self.guard.during(load).await;
        assert!(
            matches!(loaded, Ok(ConversationOperationResult::Completed { .. })),
            "{loaded:?}"
        );
    }

    /// One turn in which the model asks for `calls`, one after the other.
    async fn turn(&self, program: &str, target: &SessionRef, mut calls: Vec<Value>) -> Turn {
        if program == "codex" {
            calls.insert(0, json!({"script": LIST_CODEX_TOOLS}));
        }
        let planned = calls.len();
        self.model.plan(calls);
        let input = ConversationPromptInput {
            operation_id: (program != "codex").then(OperationId::generate),
            target: target.clone(),
            working_directory: (program == "codex").then(|| self.work.clone()),
            requested_by: self.lead.clone().into(),
            approver: None,
            message: PublicPromptContent::Agent {
                sender: self.lead.clone(),
                text: "go".to_owned().try_into().expect("text"),
            },
            effort: None,
            generation: None,
            delivery: collaboration_protocol::MessageDelivery::default(),
        };
        let prompt = async {
            ConversationClient::connect(&self.access, &target.endpoint)
                .await
                .expect("endpoint is served")
                .prompt(input, STEP, CancellationToken::new())
                .await
        };
        let ended = self.guard.during(prompt).await;
        self.keep(target);
        assert!(
            matches!(ended, Ok(ConversationOperationResult::Completed { .. })),
            "{program}: {ended:?}; {:?}",
            self.model.results()
        );
        let mut results = self.model.results();
        assert_eq!(results.len(), planned, "{program}: {results:?}");
        if program == "codex" {
            results.remove(0);
        }
        Turn {
            servers: self.model.offered_servers(),
            results,
        }
    }

    /// Writes what the model was sent and what the calls gave back, for the one who judges.
    fn keep(&self, target: &SessionRef) {
        let session = format!(
            "{}.{}",
            String::from(target.endpoint.endpoint_id.clone()),
            String::from(target.session_id.clone())
        );
        let folder = declared("WHOLE_WAY_OUTPUT");
        let case = case();
        let requests: String = self
            .model
            .requests()
            .iter()
            .map(|request| format!("{request}\n"))
            .collect();
        std::fs::write(
            folder.join(format!("{case}.{session}.requests.jsonl")),
            requests,
        )
        .expect("raw requests");
        let summary = json!({
            "offeredServers": self.model.offered_servers(),
            "offeredTools": self.model.offered(),
            "results": self.model.results(),
            "portsConnectedTo": self.guard.seen(),
            "portOfThisHost": self.router_port,
        });
        std::fs::write(
            folder.join(format!("{case}.{session}.seen.json")),
            serde_json::to_vec_pretty(&summary).expect("summary"),
        )
        .expect("summary");
    }

    async fn stop(self) {
        // The guard sees what these programs connect to: it sees them reach this Host.
        let sees = self.guard.sees(self.router_port);
        let sees = timeout(self.clock.as_ref(), Duration::from_secs(20), sees).await;
        assert!(matches!(sees, Ok(true)), "{:?}", self.guard.seen());
        self.runtime.shutdown().await.expect("Host shutdown");
        self.central.close().await.expect("Central shutdown");
        drop(self.clock);
    }
}

/// A chat that a person opened, which joins this Host and is its first caller.
async fn admitted_lead(
    central: &collaboration_central_tokio::test_support::MachineLinkFixture,
    runtime: &CollaborationRuntime,
) -> SessionRef {
    let admission = runtime
        .interactive_session_admission()
        .expect("interactive admission");
    let input = |approval_id| InteractiveAdmissionInput {
        session_id: LEAD.to_owned(),
        workspace_id: SESSION_WORKSPACE.to_owned(),
        harness: Some("codex".to_owned()),
        approval_id,
    };
    let InteractiveAdmissionOutcome::PendingApproval(approval) =
        admission.admit(input(None)).await.expect("approval raised")
    else {
        panic!("a chat did not ask for its owner's approval");
    };
    let approval = approval.approval_id.as_str().to_owned();
    central
        .approve_session_as_owner(&approval)
        .await
        .expect("the owner approves");
    let InteractiveAdmissionOutcome::Admitted(lead) = admission
        .admit(input(Some(approval)))
        .await
        .expect("admitted")
    else {
        panic!("the approved chat was not admitted");
    };
    lead.session
}

/// The model's call of `tool` on the server `server`, under the name that `program` gives it.
fn call(program: &str, server: &str, tool: &str, input: Value) -> Value {
    if program == "codex" {
        let namespace = format!("mcp__{}", server.replace('-', "_"));
        json!({"tool": tool, "namespace": namespace, "input": input})
    } else {
        json!({"tool": format!("mcp__{server}__{tool}"), "input": input})
    }
}

/// The session that a `conversation_create` of the model's started.
fn created_by_the_model(result: &str) -> SessionRef {
    let result: Value = serde_json::from_str(result).expect("a tool result");
    let text = result["content"].as_str().expect("the tool's answer");
    let answer: Value = serde_json::from_str(text).unwrap_or_else(|_| panic!("{text}"));
    assert_eq!(answer["kind"], "created", "{answer}");
    serde_json::from_value(answer["target"].clone()).expect("the started session")
}

const PROGRAMS: [&str; 2] = ["claude", "codex"];

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires installed Claude and Codex, signed CODEX_ROUTER_BINARY and WHOLE_WAY_OUTPUT"]
async fn helpers_have_the_routers_tools_once_and_a_helper_starts_a_helper() {
    let way = WholeWay::start(PlainSet::LeftOut).await;

    for program in PROGRAMS {
        let session = way.create(program).await;
        let mut calls = vec![call(program, "router-session", "endpoints_list", json!({}))];
        if program == "claude" {
            let create = json!({
                "operationId": OperationId::generate(), "endpoint": way.endpoint("claude"),
                "workingDirectory": way.work, "access": "workspace-write",
                "createdBy": session, "mode": "auto",
            });
            calls.push(call(
                program,
                "router-session",
                "conversation_create",
                create,
            ));
        }
        let turn = way.turn(program, &session, calls).await;

        assert_eq!(
            turn.servers,
            ["router-coordination", "router-session", "router-workspace"],
            "{program}"
        );
        let endpoints = &turn.results[0];
        assert!(endpoints.contains("claude-local"), "{program}: {endpoints}");
        if program == "claude" {
            let helper = created_by_the_model(&turn.results[1]);
            assert_ne!(helper, session);
            let calls = vec![call(program, "router-session", "endpoints_list", json!({}))];
            let of_helper = way.turn(program, &helper, calls).await;
            assert_eq!(of_helper.servers, turn.servers, "the helper of the helper");
            assert!(of_helper.results[0].contains("claude-local"));
        }
    }
    way.stop().await;
}

/// The same way in a Host that does not know the person's settings: the fault, and the answer
/// that a session gets when it calls the wrong set.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires installed Claude and Codex, signed CODEX_ROUTER_BINARY and WHOLE_WAY_OUTPUT"]
async fn without_the_change_helpers_have_both_sets_and_the_plain_one_names_the_other() {
    let way = WholeWay::start(PlainSet::Kept).await;

    for program in PROGRAMS {
        let session = way.create(program).await;
        let inbox = json!({"callerSessionId": session.session_id});
        let calls = vec![call(
            program,
            "agent-router-coordination",
            "message_inbox",
            inbox,
        )];
        let turn = way.turn(program, &session, calls).await;

        assert_eq!(
            turn.servers,
            [
                "agent-router-coordination",
                "agent-router-session",
                "agent-router-workspace",
                "router-coordination",
                "router-session",
                "router-workspace"
            ],
            "{program}"
        );
        let refused = &turn.results[0];
        assert!(
            refused.contains("Use the same tool of `router-coordination`."),
            "{program}: {refused}"
        );
    }
    way.stop().await;
}

/// A Codex session that is loaded again by another app server has its tools as on its first day
/// (T-0317).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires installed Claude and Codex, signed CODEX_ROUTER_BINARY and WHOLE_WAY_OUTPUT"]
async fn a_codex_session_that_is_loaded_again_keeps_its_tools() {
    let mut way = WholeWay::start(PlainSet::LeftOut).await;
    let session = way.create("codex").await;
    let endpoints = || call("codex", "router-session", "endpoints_list", json!({}));
    let first_day = way.turn("codex", &session, vec![endpoints()]).await;
    assert!(first_day.results[0].contains("claude-local"));

    way.codex_starts_again().await;
    way.load(&session).await;
    // The history holds the list and the call of the first day, so the plan starts after them.
    let calls = vec![
        endpoints(),
        json!({"script": LIST_CODEX_TOOLS}),
        endpoints(),
    ];
    let again = way.turn("codex", &session, calls).await;

    let offered = &again.results[1];
    for tools in ["session", "coordination", "workspace"] {
        assert!(
            offered.contains(&format!("mcp__router_{tools}__")),
            "{offered}"
        );
    }
    assert!(!offered.contains("mcp__agent_router"), "{offered}");
    let called = &again.results[2];
    assert!(called.contains("claude-local"), "{called}");
    way.stop().await;
}
