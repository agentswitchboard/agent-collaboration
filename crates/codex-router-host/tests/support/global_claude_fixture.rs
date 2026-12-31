//! Real common Host startup fixture with a local SDK module that invokes the selected Claude CLI.

use codex_router_host::{
    CollaborationRuntime, CollaborationRuntimeInputs, ExternalProviderLaunchBinding,
    ExternalProviderStartup,
};
use collaboration_client::CollaborationClient;
use collaboration_protocol::{ChannelDescription, EndpointAvailability};
use serde::Deserialize;
use std::{
    fs,
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
};

pub const GLOBAL_VERSION: &str = "9.9.1-global-fixture";
pub const BUNDLED_VERSION: &str = "0.0.1-bundled-fixture";

#[derive(Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum HarnessIdentity {
    GlobalHarness,
    BundledHarness,
}

#[derive(Debug, Deserialize)]
pub struct NativeExecutionReceipt {
    pub invoked_executable: PathBuf,
    pub identity: HarnessIdentity,
    pub version: String,
}

#[derive(Debug, Deserialize)]
pub struct SdkDispatchReceipt {
    pub selected_executable: PathBuf,
    pub version_stdout: String,
}

pub struct HarnessSelectionFixture {
    _private_root: tempfile::TempDir,
    runtime_directory: PathBuf,
    pub global_directory: PathBuf,
    pub global_executable: PathBuf,
    pub bundled_executable: PathBuf,
    sdk: PathBuf,
    sdk_dispatch_receipt: PathBuf,
    native_execution_receipt: PathBuf,
}

pub struct StartupObservation {
    pub availability: EndpointAvailability,
    pub sdk_dispatch: Option<SdkDispatchReceipt>,
    pub native_execution: Option<NativeExecutionReceipt>,
    pub published_channels: Vec<ChannelDescription>,
}

impl HarnessSelectionFixture {
    #[expect(clippy::expect_used, reason = "Fail malformed fixed fixtures.")]
    pub fn create(include_global_executable: bool) -> Self {
        let private_root = tempfile::Builder::new()
            .prefix("global-harness-")
            .tempdir_in("/tmp")
            .expect("private fixture root with bounded Unix socket paths");
        fs::set_permissions(private_root.path(), fs::Permissions::from_mode(0o700))
            .expect("private fixture root permissions");
        let runtime_directory = private_root.path().join("runtime");
        let global_directory = private_root.path().join("global-bin");
        let bundled_directory = private_root.path().join("sdk-bundled");
        for directory in [&runtime_directory, &global_directory, &bundled_directory] {
            fs::create_dir(directory).expect("fixture directory");
            fs::set_permissions(directory, fs::Permissions::from_mode(0o700))
                .expect("private fixture directory permissions");
        }
        let global_executable = global_directory.join("claude");
        let bundled_executable = bundled_directory.join("claude");
        if include_global_executable {
            Self::write_native_executable(&global_executable, "globalHarness", GLOBAL_VERSION);
        }
        Self::write_native_executable(&bundled_executable, "bundledHarness", BUNDLED_VERSION);
        let sdk = crate::provider_fixture_launch::sdk_package(
            private_root.path(),
            &format!(
                r#"export * from {};
                   import {{ execFileSync }} from "node:child_process";
                   import {{ writeFileSync, realpathSync }} from "node:fs";
                   const selected = process.env.CLAUDE_CODE_EXECUTABLE || {};
                   const receipt = process.env.GLOBAL_HARNESS_FIXTURE_ADAPTER_RECEIPT;
                   const record = version_stdout => writeFileSync(receipt, JSON.stringify({{
                     selected_executable: realpathSync(selected), version_stdout
                   }}));
                   record("");
                   record(execFileSync(selected, ["--version"], {{encoding:"utf8"}}).trim());"#,
                serde_json::json!(crate::provider_fixture_launch::fake_sdk()),
                serde_json::json!(bundled_executable),
            ),
        );
        let sdk_dispatch_receipt = private_root.path().join("sdk-dispatch.json");
        let native_execution_receipt = private_root.path().join("native-execution.json");
        Self {
            _private_root: private_root,
            runtime_directory,
            global_directory,
            global_executable,
            bundled_executable,
            sdk,
            sdk_dispatch_receipt,
            native_execution_receipt,
        }
    }

    #[expect(clippy::expect_used, reason = "Fail malformed fixed fixtures.")]
    fn write_native_executable(executable: &Path, identity: &str, version: &str) {
        node_test_fixture::write_node_fixture(
            executable,
            "global-claude-native-agent.ts",
            &serde_json::json!({"identity":identity,"version":version}),
        )
        .expect("native fixture executable");
    }

    pub async fn observe_startup(&self) -> StartupObservation {
        self.observe_startup_with_environment(Vec::new()).await
    }

    #[expect(clippy::expect_used, reason = "Fail malformed fixed fixtures.")]
    pub async fn observe_startup_with_environment(
        &self,
        additional_environment: Vec<(String, String)>,
    ) -> StartupObservation {
        let mut binding = ExternalProviderLaunchBinding::claude(
            node_test_fixture::node_executable().expect("fixture Node"),
            Vec::new(),
        )
        .expect("fixture Claude binding");
        binding.launch.environment = vec![
            (
                "SWITCHBOARD_CLAUDE_SDK_PATH".to_owned(),
                self.sdk.to_string_lossy().into_owned(),
            ),
            (
                "PATH".to_owned(),
                self.global_directory.to_string_lossy().into_owned(),
            ),
            // Prevent an inherited owner executable from entering this fixture.
            // The common composer must replace this empty selection with global PATH truth.
            ("CLAUDE_CODE_EXECUTABLE".to_owned(), String::new()),
            (
                "GLOBAL_HARNESS_FIXTURE_ADAPTER_RECEIPT".to_owned(),
                self.sdk_dispatch_receipt.to_string_lossy().into_owned(),
            ),
            (
                "GLOBAL_HARNESS_FIXTURE_NATIVE_RECEIPT".to_owned(),
                self.native_execution_receipt.to_string_lossy().into_owned(),
            ),
        ];
        binding.launch.environment.extend(additional_environment);
        let runtime = CollaborationRuntime::start_with_external_providers(
            CollaborationRuntimeInputs {
                mcp_stdio_bridge: None,
                directory: self.runtime_directory.clone(),
                codex_home: self.runtime_directory.clone(),
                backend_socket: self.runtime_directory.join("backend.sock"),
                mcp_bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
                native_schema: None,
                peer_registry_directory: None,
                remote_control_server_name: None,
                owner_human_id: None,
            },
            vec![ExternalProviderStartup::Launch(Box::new(binding))],
        )
        .await
        .expect("real common startup and provider storage");
        let client =
            CollaborationClient::connect(&self.runtime_directory, "global-harness-proof", "1")
                .await
                .expect("real endpoint inventory client");
        let inventory = client
            .list_endpoints()
            .await
            .expect("real endpoint inventory");
        let endpoint = inventory
            .endpoints
            .iter()
            .find(|endpoint| String::from(endpoint.endpoint.endpoint_id.clone()) == "claude-local")
            .expect("Claude endpoint disposition");
        let availability = endpoint.availability.clone();
        let published_channels = endpoint.channels.clone();
        drop(client);
        runtime
            .shutdown()
            .await
            .expect("owned runtime and SDK shutdown");
        let sdk_dispatch = self.sdk_dispatch_receipt.exists().then(|| {
            serde_json::from_slice(&fs::read(&self.sdk_dispatch_receipt).expect("SDK receipt"))
                .expect("typed SDK dispatch receipt")
        });
        let native_execution = self.native_execution_receipt.exists().then(|| {
            serde_json::from_slice(
                &fs::read(&self.native_execution_receipt).expect("native receipt"),
            )
            .expect("typed real native execution receipt")
        });
        eprintln!(
            "global harness process receipts: availability={availability:?}; sdk={sdk_dispatch:?}; native={native_execution:?}"
        );
        StartupObservation {
            availability,
            sdk_dispatch,
            native_execution,
            published_channels,
        }
    }
}
