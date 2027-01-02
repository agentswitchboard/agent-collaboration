//! Compiled-CLI conversations against the real collaboration API, whose in-Host composition
//! drives a scripted provider backend; fixture assertions fail fast at that boundary.

use collaboration_mcp::test_support::ServedCollaborationApi;
use collaboration_service::ApplicationFixture;
use serde_json::{Value, json};
use std::{os::unix::fs::DirBuilderExt, sync::Arc};

use agent_session_inventory::test_support::fake_api_support;
#[path = "../provider_conversation_cli/scripted_provider_backend.rs"]
mod scripted_provider_backend;
use fake_api_support::{FakeCollaborationApi, FakeReply};
use scripted_provider_backend::{ScriptedAnswer, ScriptedProviderBackend, ScriptedStep};

const SERVICE_ID: &str = "00000000-0000-4000-8000-000000000001";
const SERVICE_EPOCH: &str = "00000000-0000-4000-8000-000000000002";
const ENDPOINT_ID: &str = "claude-fixture";
const CREATE_OPERATION: &str = "019c6e27-e55b-73d1-87d8-4e01f1f75101";
const PROMPT_OPERATION: &str = "019c6e27-e55b-73d1-87d8-4e01f1f75102";
const WRONG_GENERATION_OPERATION: &str = "019c6e27-e55b-73d1-87d8-4e01f1f75103";
const LOST_RESPONSE_OPERATION: &str = "019c6e27-e55b-73d1-87d8-4e01f1f75104";
const LOAD_OPERATION: &str = "019c6e27-e55b-73d1-87d8-4e01f1f75105";
const CANCEL_OPERATION: &str = "019c6e27-e55b-73d1-87d8-4e01f1f75106";

#[path = "../provider_conversation_cli/common_operation_tests.rs"]
mod common_operation_tests;

#[path = "../provider_conversation_cli/full_access_approval_tests.rs"]
mod full_access_approval_tests;

#[path = "../provider_conversation_cli/create_and_prompt_tests.rs"]
mod create_and_prompt_tests;

#[tokio::test]
#[ignore = "requires an explicitly selected authenticated Cursor ACP runtime"]
async fn live_cursor_create_wait_prompt_wait_through_compiled_cli() {
    use codex_router_host::{
        CollaborationRuntime, CollaborationRuntimeInputs, ExternalProviderLaunchBinding,
    };
    use collaboration_client::CollaborationClient;
    use collaboration_client::protocol::{
        ChannelDescription, CodexGeneration, EndpointId, EndpointRef, OperationId, SessionId,
        SessionRef,
    };

    let executable = std::env::var_os("CODEX_ROUTER_TEST_EXTERNAL_ACP_EXECUTABLE")
        .map(std::path::PathBuf::from)
        .expect("external ACP executable");
    let arguments = std::env::var("CODEX_ROUTER_TEST_EXTERNAL_ACP_ARGUMENTS")
        .ok()
        .map(|encoded| serde_json::from_str::<Vec<String>>(&encoded).expect("JSON argument array"))
        .unwrap_or_default();
    let cwd = std::env::var_os("CODEX_ROUTER_TEST_EXTERNAL_ACP_CWD")
        .map(std::path::PathBuf::from)
        .expect("external ACP cwd");
    let service_directory = std::env::var_os("CODEX_ROUTER_TEST_EXTERNAL_ACP_SERVICE_DIRECTORY")
        .map(std::path::PathBuf::from)
        .expect("owned service directory");
    std::fs::create_dir_all(&service_directory).expect("service directory");

    let runtime = Box::pin(CollaborationRuntime::start_with_external_providers(
        CollaborationRuntimeInputs {
            mcp_stdio_bridge: None,
            directory: service_directory.clone(),
            codex_home: std::env::var_os("CODEX_HOME")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| cwd.clone()),
            backend_socket: service_directory.join("unused-backend.sock"),
            mcp_bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
            native_schema: None,
            peer_registry_directory: None,
            remote_control_server_name: None,
            owner_human_id: None,
        },
        vec![codex_router_host::ExternalProviderStartup::Launch(
            Box::new(
                ExternalProviderLaunchBinding::cursor(executable, arguments)
                    .expect("Cursor provider binding"),
            ),
        )],
    ))
    .await
    .expect("collaboration runtime");

    let control = CollaborationClient::connect(&service_directory, "live-cli-setup", "1")
        .await
        .expect("API setup client");
    let inventory = control.list_endpoints().await.expect("endpoint inventory");
    let provider = inventory
        .endpoints
        .iter()
        .find(|record| String::from(record.endpoint.endpoint_id.clone()) == "cursor-local")
        .expect("Cursor endpoint");
    let generation_number = provider
        .channels
        .iter()
        .find_map(|channel| match channel {
            ChannelDescription::ExternalProvider {
                binding_generation, ..
            } => Some(*binding_generation),
            _ => None,
        })
        .expect("Cursor generation");
    let generation = CodexGeneration {
        service_epoch: inventory.service_epoch,
        generation: generation_number,
    };
    let actor = SessionRef {
        endpoint: EndpointRef {
            service_id: provider.endpoint.service_id.clone(),
            endpoint_id: EndpointId::try_from("codex-local".to_owned()).expect("actor endpoint"),
        },
        session_id: SessionId::try_from("live-cli-caller".to_owned()).expect("actor session"),
    };
    drop(control);

    let create_operation = OperationId::generate();
    let create = run_cli(
        &service_directory,
        vec![
            "conversation".to_owned(),
            "provider".to_owned(),
            "create".to_owned(),
            "--operation-id".to_owned(),
            create_operation.as_str().to_owned(),
            "--endpoint".to_owned(),
            serde_json::to_string(&provider.endpoint).expect("endpoint JSON"),
            "--generation".to_owned(),
            serde_json::to_string(&generation).expect("generation JSON"),
            "--created-by".to_owned(),
            serde_json::to_string(&actor).expect("creator JSON"),
            "--approver".to_owned(),
            serde_json::to_string(&actor).expect("approver JSON"),
            "--cwd".to_owned(),
            cwd.display().to_string(),
            "--access".to_owned(),
            "write-restricted".to_owned(),
            "--json".to_owned(),
        ],
    )
    .await;
    assert_eq!(
        create.status.code(),
        Some(0),
        "create stdout={} stderr={}",
        String::from_utf8_lossy(&create.stdout),
        String::from_utf8_lossy(&create.stderr)
    );
    let create_wait = run_wait(&service_directory, create_operation.as_str()).await;
    let create_wait_json: Value =
        serde_json::from_slice(&create_wait.stdout).expect("create wait JSON");
    assert_eq!(create_wait.status.code(), Some(0), "{create_wait_json}");
    let target = create_wait_json
        .pointer("/result/record/output/settlement/target")
        .cloned()
        .expect("created provider target");

    let prompt_operation = OperationId::generate();
    let prompt = run_cli(
        &service_directory,
        vec![
            "conversation".to_owned(),
            "provider".to_owned(),
            "prompt".to_owned(),
            "--operation-id".to_owned(),
            prompt_operation.as_str().to_owned(),
            "--target".to_owned(),
            target.to_string(),
            "--generation".to_owned(),
            serde_json::to_string(&generation).expect("generation JSON"),
            "--requested-by".to_owned(),
            serde_json::to_string(&actor).expect("requester JSON"),
            "--approver".to_owned(),
            serde_json::to_string(&actor).expect("approver JSON"),
            "--text".to_owned(),
            "Reply with exactly PR2_CLI_LIVE_OK and no other text.".to_owned(),
            "--json".to_owned(),
        ],
    )
    .await;
    assert_eq!(
        prompt.status.code(),
        Some(0),
        "prompt stdout={} stderr={}",
        String::from_utf8_lossy(&prompt.stdout),
        String::from_utf8_lossy(&prompt.stderr)
    );
    let prompt_wait = run_wait(&service_directory, prompt_operation.as_str()).await;
    let prompt_wait_json: Value =
        serde_json::from_slice(&prompt_wait.stdout).expect("prompt wait JSON");
    assert_eq!(prompt_wait.status.code(), Some(0), "{prompt_wait_json}");
    assert_eq!(
        prompt_wait_json.pointer("/result/record/operation/target"),
        Some(&target)
    );
    assert_eq!(
        prompt_wait_json.pointer("/result/record/output/settlement/response"),
        Some(&json!("PR2_CLI_LIVE_OK"))
    );
    eprintln!(
        "live Cursor CLI target={} createOperation={} promptOperation={} settlement={}",
        target,
        create_operation.as_str(),
        prompt_operation.as_str(),
        prompt_wait_json
    );

    runtime.shutdown().await.expect("runtime shutdown");
}

async fn run_wait(root: &std::path::Path, operation_id: &str) -> std::process::Output {
    run_cli(
        root,
        vec![
            "conversation",
            "operation",
            "wait",
            "--operation-id",
            operation_id,
            "--timeout-seconds",
            "60",
            "--json",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
    )
    .await
}

#[expect(
    clippy::expect_used,
    reason = "Invalid test fixtures must fail immediately instead of masking the failed setup."
)]
fn fixture_directory(label: &str) -> std::path::PathBuf {
    let root = std::path::PathBuf::from("/tmp").join(format!(
        "pc-{label}-{}",
        collaboration_client::board::ProjectId::generate().as_str()
    ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .expect("fixture directory");
    root
}

/// The real collaboration API on a private directory, with the provider endpoint published
/// and its backend answering from `steps`.
struct ProviderFixture {
    root: std::path::PathBuf,
    served: ServedCollaborationApi,
    backend: ScriptedProviderBackend,
}

impl ProviderFixture {
    fn start(label: &str, steps: Vec<ScriptedStep>) -> Self {
        Self::start_with(label, steps, 7)
    }

    #[expect(
        clippy::expect_used,
        reason = "Invalid test fixtures must fail immediately instead of masking the failed setup."
    )]
    /// `binding_generation` is the backend's current binding; the published endpoint always
    /// advertises generation 7, as the CLI reads it.
    fn start_with(label: &str, steps: Vec<ScriptedStep>, binding_generation: u64) -> Self {
        let root = fixture_directory(label);
        let binding = serde_json::from_value(json!({
            "endpoint":endpoint(),"bindingId":"fixture-binding",
            "runtime":{"provider":"claudeCode","runtimeName":"fixture"},
            "transport":"stdioAcp",
            "generation":{"serviceEpoch":SERVICE_EPOCH,"generation":binding_generation},
            "capabilities":[
                {"name":"create","status":"supported","evidence":"advertised"},
                {"name":"prompt","status":"supported","evidence":"advertised"},
                {"name":"load","status":"supported","evidence":"advertised"},
                {"name":"cancel","status":"supported","evidence":"advertised"}
            ]
        }))
        .expect("provider binding");
        let backend = ScriptedProviderBackend::new(binding, steps);
        let description = serde_json::from_value(json!({
            "endpoint":endpoint(),"label":"Claude fixture",
            "availability":{"state":"available","observedAt":"2026-09-24T00:00:00Z"},
            "channels":[{"kind":"externalProvider","transport":"stdioAcp","bindingId":"fixture-binding","bindingGeneration":7,
                "runtime":{"provider":"claudeCode","runtimeName":"fixture"},
                "capabilities":[{"name":"create","status":"supported","evidence":"advertised"},
                    {"name":"prompt","status":"supported","evidence":"advertised"},
                    {"name":"load","status":"supported","evidence":"advertised"},
                    {"name":"cancel","status":"supported","evidence":"advertised"}]}]
        }))
        .expect("provider endpoint");
        let identity = ApplicationFixture::new(SERVICE_ID, SERVICE_EPOCH)
            .expect("service identity")
            .with_endpoints(vec![description])
            .expect("endpoint inventory")
            .with_provider_conversation_backend(Arc::new(backend.clone()));
        let served = ServedCollaborationApi::start(&root, (identity).build())
            .expect("served collaboration API");
        Self {
            root,
            served,
            backend,
        }
    }

    fn root(&self) -> &std::path::Path {
        &self.root
    }

    #[expect(
        clippy::expect_used,
        reason = "Invalid test fixtures must fail immediately instead of masking the failed setup."
    )]
    /// Stops the API, requires every scripted provider operation to have run, and removes
    /// the directory.
    async fn finish(self) {
        self.served.stop().await.expect("collaboration API stops");
        assert!(
            self.backend.remaining().is_empty(),
            "unperformed provider operations: {:?}",
            self.backend.remaining()
        );
        std::fs::remove_dir(&self.root).expect("directory cleanup");
    }
}

/// A create the provider admits, then settles with the created target.
fn create_steps(check: impl FnOnce(&Value) + Send + 'static) -> Vec<ScriptedStep> {
    vec![
        ScriptedStep::new(
            "create",
            check,
            ScriptedAnswer::Answer(
                json!({"admission":"admitted","operation":operation_snapshot(
                CREATE_OPERATION, "conversationCreate", None, "admitted", "none")}),
            ),
        ),
        ScriptedStep::new(
            "wait",
            |request| assert_eq!(request["operationId"], CREATE_OPERATION),
            ScriptedAnswer::Answer(json!({
                "operation":operation_snapshot(CREATE_OPERATION, "conversationCreate", Some(target()), "terminal", "applied"),
                "output":{"kind":"available","settlement":{"kind":"created","target":target(),
                    "effectiveSettings":{"requestedPolicy":{"access":"workspace-write"},"mappingStatus":"verified","authentication":"authenticated"}}}
            })),
        ),
    ]
}

/// A prompt the provider admits, then completes.
fn prompt_steps(check: impl FnOnce(&Value) + Send + 'static) -> Vec<ScriptedStep> {
    vec![
        ScriptedStep::new(
            "prompt",
            check,
            ScriptedAnswer::Answer(
                json!({"admission":"admitted","operation":operation_snapshot(
                PROMPT_OPERATION, "conversationPrompt", Some(target()), "admitted", "none")}),
            ),
        ),
        ScriptedStep::new(
            "wait",
            |request| assert_eq!(request["operationId"], PROMPT_OPERATION),
            ScriptedAnswer::Answer(json!({
                "operation":operation_snapshot(PROMPT_OPERATION, "conversationPrompt", Some(target()), "terminal", "applied"),
                "output":{"kind":"available","settlement":{"kind":"promptCompleted","target":target(),"stopReason":"end_turn","response":"fixture reply"}}
            })),
        ),
    ]
}

/// A load the provider admits, then settles with the loaded target.
fn load_steps(check: impl FnOnce(&Value) + Send + 'static) -> Vec<ScriptedStep> {
    vec![
        ScriptedStep::new(
            "load",
            check,
            ScriptedAnswer::Answer(
                json!({"admission":"admitted","operation":operation_snapshot(
                LOAD_OPERATION, "conversationLoad", Some(target()), "admitted", "none")}),
            ),
        ),
        ScriptedStep::new(
            "wait",
            |request| assert_eq!(request["operationId"], LOAD_OPERATION),
            ScriptedAnswer::Answer(json!({
                "operation":operation_snapshot(LOAD_OPERATION, "conversationLoad", Some(target()), "terminal", "applied"),
                "output":{"kind":"available","settlement":{"kind":"loaded","target":target(),"effectiveSettings":{
                    "requestedPolicy":{"access":"workspace-write"},"mappingStatus":"verified","authentication":"authenticated"
                }}}
            })),
        ),
    ]
}

#[expect(
    clippy::expect_used,
    reason = "Invalid test fixtures must fail immediately instead of masking the failed setup."
)]
#[expect(
    clippy::indexing_slicing,
    reason = "The fixture protocol and assertions use established positions in their prepared inputs."
)]
fn common_result(stdout: &[u8]) -> Value {
    let lines: Vec<Value> = String::from_utf8_lossy(stdout)
        .lines()
        .map(|line| serde_json::from_str(line).expect("CLI JSON line"))
        .collect();
    assert!(
        (2..=3).contains(&lines.len()),
        "operation IDs must precede the result"
    );
    assert!(matches!(
        lines[0]["kind"].as_str(),
        Some("conversationOperationStarted" | "conversationCreateStarted")
    ));
    if lines.len() == 3 {
        assert_eq!(lines[1]["kind"], "conversationOperationStarted");
    }
    lines.last().expect("result line").clone()
}

#[expect(
    clippy::indexing_slicing,
    reason = "The fixture protocol and assertions use established positions in their prepared inputs."
)]
fn operation_snapshot(
    operation_id: &str,
    operation: &str,
    target_value: Option<Value>,
    stage: &str,
    effect: &str,
) -> Value {
    let mut value = json!({
        "operationId":operation_id,"operation":operation,
        "binding":{"kind":"externalProvider","binding":{
            "endpoint":endpoint(),"bindingId":"fixture-binding",
            "runtime":{"provider":"claudeCode","runtimeName":"fixture"},
            "transport":"stdioAcp","generation":generation(),
            "capabilities":[
                {"name":"create","status":"supported","evidence":"advertised"},
                {"name":"prompt","status":"supported","evidence":"advertised"},
                {"name":"callerDetach","status":"supported","evidence":"routerQualified"}
            ]
        }},
        "stage":stage,"effect":effect,"reconciliation":"unresolved",
        "admittedAt":"2026-09-20T00:00:00Z"
    });
    if let Some(target_value) = target_value {
        value["target"] = target_value;
    }
    value
}

fn endpoint() -> Value {
    json!({"serviceId":SERVICE_ID,"endpointId":ENDPOINT_ID})
}

fn generation() -> Value {
    json!({"serviceEpoch":SERVICE_EPOCH,"generation":7})
}

fn target() -> Value {
    json!({"endpoint":endpoint(),"sessionId":"provider-thread"})
}

fn actor() -> String {
    json!({"endpoint":{"serviceId":SERVICE_ID,"endpointId":"codex-local"},"sessionId":"caller"})
        .to_string()
}

fn create_arguments(operation_id: &str) -> Vec<String> {
    vec![
        "conversation",
        "create",
        "--operation-id",
        operation_id,
        "--endpoint",
        &endpoint().to_string(),
        "--generation",
        &generation().to_string(),
        "--from",
        &actor(),
        "--approver",
        &actor(),
        "--cwd",
        "/tmp/project",
        "--access",
        "workspace-write",
        "--json",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

fn prompt_arguments(operation_id: &str) -> Vec<String> {
    vec![
        "conversation",
        "prompt",
        "--operation-id",
        operation_id,
        "--to",
        &target().to_string(),
        "--generation",
        &generation().to_string(),
        "--from",
        &actor(),
        "--approver",
        &actor(),
        "--text",
        "hello",
        "--timeout-seconds",
        "1",
        "--json",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

#[expect(
    clippy::expect_used,
    reason = "Invalid test fixtures must fail immediately instead of masking the failed setup."
)]
async fn run_cli(root: &std::path::Path, arguments: Vec<String>) -> std::process::Output {
    tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args(arguments)
        .arg("--service-directory")
        .arg(root)
        .output()
        .await
        .expect("CLI")
}

#[expect(
    clippy::expect_used,
    reason = "Invalid test fixtures must fail immediately instead of masking the failed setup."
)]
fn cleanup_unpublished_fixture(root: &std::path::Path) {
    std::fs::remove_dir(root).expect("directory cleanup");
}

#[test]
fn conversation_create_help_explains_codex_and_provider_setting_rules() {
    use std::process::Command;
    let output = Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args(["conversation", "create", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let help = String::from_utf8_lossy(&output.stdout);
    let words = help.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        words.contains("--model and --effort are required for Codex endpoints"),
        "{help}"
    );
    assert!(
        words.contains("Omitting --mode defaults to auto on every endpoint")
            && words.contains(
                "ACP agents (Claude, Cursor, Antigravity) also accept other advertised modes"
            ),
        "{help}"
    );
    assert!(
        words.contains("accept advertised --model and --effort values"),
        "{help}"
    );
    assert!(help.contains("--fast <FAST>"), "{help}");
    assert!(help.contains("--mode <MODE>"), "{help}");
    assert!(help.contains("--model <MODEL>"), "{help}");
    assert!(help.contains("--effort <EFFORT>"), "{help}");
}
