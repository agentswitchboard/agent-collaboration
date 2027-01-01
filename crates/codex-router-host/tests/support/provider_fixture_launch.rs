//! Launches repository-owned ACP and SDK fixtures for Host integration tests.
#![expect(
    clippy::expect_used,
    reason = "A missing test-owned provider must fail its test."
)]

pub fn launch(program: &str, arguments: Vec<String>) -> codex_router_host::ExternalProviderLaunch {
    let script = node_test_fixture::fixture_program(program);
    codex_router_host::ExternalProviderLaunch {
        env_policy: Default::default(),
        persistence_target: acp_client_runtime::ProviderPersistenceTarget::Unspecified,
        executable: std::path::PathBuf::from("node"),
        arguments: std::iter::once(script.to_string_lossy().into_owned())
            .chain(arguments)
            .collect(),
        environment: Vec::new(),
    }
}

pub fn fake_sdk() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../providers/claude-sdk/fake-sdk.ts")
        .canonicalize()
        .expect("SDK fixture")
}

pub fn sdk_package(root: &std::path::Path, module: &str) -> std::path::PathBuf {
    let directory = root.join("claude-sdk");
    std::fs::create_dir_all(&directory).expect("SDK fixture directory");
    std::fs::write(
        directory.join("package.json"),
        serde_json::json!({"name":"@anthropic-ai/claude-agent-sdk","version":"0.3.341"})
            .to_string(),
    )
    .expect("SDK fixture metadata");
    let sdk = directory.join("sdk.mjs");
    std::fs::write(&sdk, module).expect("SDK fixture module");
    sdk
}

/// Record only the SDK options under test, never injected headers or account credentials.
pub fn recording_sdk(
    receipt: &std::path::Path,
) -> codex_router_host::ExternalProviderLaunchBinding {
    let module = format!(
        r#"
        import * as fixture from {source};
        export * from {source};
        import {{readFileSync, writeFileSync, existsSync, renameSync}} from 'node:fs';
        const path = {path};
        function record(method, params) {{
            const calls = existsSync(path) ? JSON.parse(readFileSync(path, "utf8")) : [];
            calls.push({{method, params}});
            writeFileSync(path + ".tmp", JSON.stringify(calls));
            renameSync(path + ".tmp", path);
        }}
        export function query(input) {{
            const {{permissionMode, additionalDirectories, settings, resume, sessionId}} = input.options;
            record("query", {{permissionMode, additionalDirectories, settings, resume, sessionId}});
            const session = fixture.query(input);
            const setMode = session.setPermissionMode;
            session.setPermissionMode = mode => {{
                record("setPermissionMode", {{mode}});
                return setMode(mode);
            }};
            return session;
        }}
        export function getSessionMessages(id, options) {{
            record("getSessionMessages", {{id}});
            return fixture.getSessionMessages(id, options);
        }}
    "#,
        source = serde_json::json!(fake_sdk()),
        path = serde_json::json!(receipt)
    );
    let sdk = sdk_package(receipt.parent().expect("receipt directory"), &module);
    let mut binding = codex_router_host::ExternalProviderLaunchBinding::claude(
        node_test_fixture::node_executable().expect("node"),
        Vec::new(),
    )
    .expect("Claude SDK binding");
    binding.launch.environment.push((
        "SWITCHBOARD_CLAUDE_SDK_PATH".into(),
        sdk.display().to_string(),
    ));
    binding
}

pub fn host_sdk(
    receipt: &std::path::Path,
    scenario: &str,
) -> codex_router_host::ExternalProviderLaunchBinding {
    let root = receipt.parent().expect("fixture root");
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/host-sdk.ts");
    let module = format!(
        "import {{ configure }} from {source}; export * from {source}; configure({receipt}, {scenario});",
        source = serde_json::json!(source),
        receipt = serde_json::json!(receipt),
        scenario = serde_json::json!(scenario)
    );
    let sdk = sdk_package(root, &module);
    let mut binding = codex_router_host::ExternalProviderLaunchBinding::claude(
        node_test_fixture::node_executable().expect("node"),
        Vec::new(),
    )
    .expect("Claude SDK binding");
    binding.launch.environment.push((
        "SWITCHBOARD_CLAUDE_SDK_PATH".into(),
        sdk.display().to_string(),
    ));
    codex_router_test_support::global_claude_fixture::declare_global_claude_fixture(
        root,
        &mut binding.launch.environment,
    )
    .expect("test-owned Claude executable");
    binding
}

use acp_client_runtime::{
    AutoPermissionMode, ModelMetadataSource, OwnTurnSignal, PreparedCompact, ProviderBehavior,
    ProviderError, ProviderFacts, ProviderInitializationAuthentication, ProviderUpdate,
    test_behavior::ClaudeLikeAutoBehavior,
};
use provider_session_machines::{ModelReasoningMetadata, ProviderSettingKind};
use session_event_model::{PromptContent, ProviderSubmission};

/// A scripted ACP peer that advertises auto and marks its own background work.
/// The Cursor endpoint supplies routing only. Cursor's login and catalogue protocols
/// are exercised separately by the Cursor fixtures.
pub struct ScriptedAcpPeer;

impl ProviderBehavior for ScriptedAcpPeer {
    fn own_turn_signal(&self, update: &serde_json::Value) -> Option<OwnTurnSignal> {
        match update.get("sessionUpdate")?.as_str()? {
            "agent_message_chunk" | "agent_thought_chunk" | "tool_call" => {
                Some(OwnTurnSignal::Works)
            }
            "usage_update"
                if update
                    .pointer("/_meta/_claude~1origin")
                    .is_some_and(serde_json::Value::is_object) =>
            {
                Some(OwnTurnSignal::Ended)
            }
            _ => None,
        }
    }

    fn initialization_authentication(&self) -> ProviderInitializationAuthentication {
        ClaudeLikeAutoBehavior.initialization_authentication()
    }
    fn can_reuse_setting_confirmation(&self, kind: ProviderSettingKind) -> bool {
        ClaudeLikeAutoBehavior.can_reuse_setting_confirmation(kind)
    }
    fn model_metadata_source(&self) -> ModelMetadataSource {
        ClaudeLikeAutoBehavior.model_metadata_source()
    }
    fn decode_model_metadata(&self, value: &serde_json::Value) -> ModelReasoningMetadata {
        ClaudeLikeAutoBehavior.decode_model_metadata(value)
    }
    fn auto_permission_mode(&self) -> AutoPermissionMode {
        ClaudeLikeAutoBehavior.auto_permission_mode()
    }
    fn observe(&self, update: ProviderUpdate) -> Result<ProviderFacts, ProviderError> {
        ClaudeLikeAutoBehavior.observe(update)
    }
    fn prepare(&self, submission: ProviderSubmission) -> Result<Vec<PromptContent>, ProviderError> {
        ClaudeLikeAutoBehavior.prepare(submission)
    }
    fn compact(&self) -> Result<PreparedCompact, ProviderError> {
        ClaudeLikeAutoBehavior.compact()
    }
}

pub fn scripted_acp(
    executable: std::path::PathBuf,
    arguments: Vec<String>,
) -> Result<codex_router_host::ExternalProviderLaunchBinding, &'static str> {
    Ok(
        codex_router_host::ExternalProviderLaunchBinding::cursor(executable, arguments)?
            .with_fixture_behavior(std::sync::Arc::new(ScriptedAcpPeer)),
    )
}
