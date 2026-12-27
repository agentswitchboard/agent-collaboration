//! Real loopback MCP/API/SQLite read wiring; catalog fixtures are not a debug Host.
use crate::picker_data_query::{SessionsPickerDataQuery, SessionsPickerRoot};
use crate::session_picker_record_loader::session_picker_record_loader;
use crate::sessions::router_connection_registry::RouterConnectionRegistry;
use crate::sessions::{
    SessionsProvider, SessionsSort, SessionsSource, discover_repository_identity,
};
use crate::{
    source_inventory_request::PickerSourceContext, source_inventory_request::SourceInventoryRequest,
};
use collaboration_client::protocol::{EndpointRef, RouterExecutableRelation};
use collaboration_runtime::NativeControlBackend;
use collaboration_runtime::NativeGenerationGate;
use collaboration_service::ApplicationFixture;
use std::{
    io::ErrorKind,
    os::unix::{fs::PermissionsExt, net::UnixListener},
    path::PathBuf,
    time::Duration,
};
use tokio_util::sync::CancellationToken;

use super::recorded_api_listener;

pub struct SourceApiFixture {
    _root: tempfile::TempDir,
    pub url: String,
    pub direct_api_url: String,
    pub endpoint: EndpointRef,
    shutdown: CancellationToken,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
    native: UnixListener,
    database: PathBuf,
    original: Vec<u8>,
    recorder: recorded_api_listener::RecordedApiListener,
}

enum SourceProviderFixture {
    CodexOnly,
    ManagedOnly,
    ManagedAndNative(Vec<serde_json::Value>),
}

#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "shared source fixture setup and teardown assert valid literal records and required resources"
)]
impl SourceApiFixture {
    pub async fn start(service: &str, model: &str) -> Self {
        Self::start_with_provider(service, model, false).await
    }

    pub async fn start_with_provider(service: &str, model: &str, include_provider: bool) -> Self {
        Self::start_fixture(
            service,
            model,
            if include_provider {
                SourceProviderFixture::ManagedOnly
            } else {
                SourceProviderFixture::CodexOnly
            },
        )
        .await
    }

    pub async fn start_with_native_jobs(
        service: &str,
        model: &str,
        jobs: Vec<serde_json::Value>,
    ) -> Self {
        Self::start_fixture(
            service,
            model,
            SourceProviderFixture::ManagedAndNative(jobs),
        )
        .await
    }

    async fn start_fixture(service: &str, model: &str, providers: SourceProviderFixture) -> Self {
        super::install_tls_provider().unwrap();
        let root = tempfile::Builder::new()
            .prefix("sel-mcp-")
            .tempdir_in("/tmp")
            .unwrap();
        let directory = std::fs::canonicalize(root.path()).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        let source_data = directory.join("source-catalog");
        std::fs::create_dir(&source_data).unwrap();
        let database = source_data.join("state_5.sqlite");
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                sqlx::sqlite::SqliteConnectOptions::new()
                    .filename(&database)
                    .create_if_missing(true),
            )
            .await
            .unwrap();
        sqlx::raw_sql("CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT, cwd TEXT, model_provider TEXT, model TEXT, reasoning_effort TEXT, source TEXT, thread_source TEXT, git_branch TEXT, git_origin_url TEXT, name TEXT, title TEXT, preview TEXT, first_user_message TEXT NOT NULL DEFAULT '', created_at_ms INTEGER, updated_at_ms INTEGER, recency_at_ms INTEGER, archived INTEGER); CREATE INDEX idx_threads_updated_at_ms ON threads(updated_at_ms DESC, id DESC);")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO threads (id,cwd,model,reasoning_effort,title,first_user_message,source,thread_source,updated_at_ms,recency_at_ms,archived) VALUES ('shared-source-id','/source/project',?,'high','Source session','User message','cli','cli',2000,2000,0)")
            .bind(model).execute(&pool).await.unwrap();
        pool.close().await;
        let original = std::fs::read(&database).unwrap();
        let native = UnixListener::bind(directory.join("native.sock")).unwrap();
        native.set_nonblocking(true).unwrap();
        let endpoint: EndpointRef = serde_json::from_value(
            serde_json::json!({"serviceId":service,"endpointId":"codex-local"}),
        )
        .unwrap();
        let description = serde_json::from_value(serde_json::json!({
            "endpoint":endpoint,"label":"Source fixture","availability":{"state":"unprobed"},
            "channels":[{"kind":"nativeCodex","transport":"unixWebSocket","path":"native.sock","schemaDigest":null,"generation":null}]
        })).unwrap();
        let mut identity = ApplicationFixture::new(service, "00000000-0000-4000-8000-000000000009")
            .unwrap()
            .with_endpoints(vec![description])
            .unwrap()
            .with_native_backend(NativeControlBackend {
                account: None,
                endpoint: endpoint.clone(),
                gate: NativeGenerationGate::default(),
                codex_home: source_data,
            })
            .unwrap();
        if !matches!(providers, SourceProviderFixture::CodexOnly) {
            use collaboration_client::protocol::{
                ProviderRequestedPolicy, RouterAccess, SessionRef,
            };

            use switchboard_session_store::ProviderOperationStore;
            use switchboard_session_store_contracts::ProviderSessionRecord;
            let target: SessionRef = serde_json::from_value(serde_json::json!({
                "endpoint":{"serviceId":service,"endpointId":"claude-local"},"sessionId":"shared-source-id"
            })).unwrap();
            let owner: SessionRef = serde_json::from_value(serde_json::json!({
                "endpoint":endpoint,"sessionId":"fixture-owner"
            }))
            .unwrap();
            let store = std::sync::Arc::new(tokio::sync::Mutex::new(
                ProviderOperationStore::open(&directory.join("provider-operations.sqlite"))
                    .await
                    .unwrap(),
            ));
            store
                .lock()
                .await
                .record_session(&ProviderSessionRecord {
                    account_profile_id: None,
                    desired_state: Default::default(),
                    antigravity_account_id: None,
                    target: target.clone(),
                    working_directory: "/source/provider".to_owned().try_into().unwrap(),
                    requested_policy: ProviderRequestedPolicy {
                        access: RouterAccess::WriteRestricted,
                    },
                    created_by: owner.clone().into(),
                    approver: owner.into(),
                    updated_at_ms: 2000,
                    resume: Default::default(),
                })
                .await
                .unwrap();
            let clock = identity.clock_for_fixture();
            identity = identity
                .with_provider_operation_store(std::sync::Arc::clone(&store))
                .with_provider_session_hub(
                    collaboration_service::provider_hub_fixture(store, clock, 16).1,
                );
            identity.endpoint_directory().publish(serde_json::from_value(serde_json::json!({
                "endpoint":target.endpoint,"label":"Source provider","availability":{"state":"unprobed"},
                "channels":[{"kind":"externalProvider","transport":"stdioAcp","bindingId":"fixture-provider","bindingGeneration":1,
                    "runtime":{"provider":"claudeCode","runtimeName":"fixture"},"capabilities":[{"name":"create","status":"supported","evidence":"advertised"}]}]
            })).unwrap()).unwrap();
        }
        if let SourceProviderFixture::ManagedAndNative(jobs) = providers {
            use claude_code_peer_messaging::{ClaudeCodeSessionRegistry, NativeClaudeJobReader};
            let output = directory.join("native-output.json");
            std::fs::write(&output, serde_json::to_vec(&jobs).unwrap()).unwrap();
            let executable = directory.join("native-list-fixture");
            node_test_fixture::write_node_fixture(
                &executable,
                "native-cli-catalogue-agent.ts",
                &serde_json::json!({"kind":"file","output":{"kind":"path","path":output}}),
            )
            .unwrap();
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
            let peers = directory.join("native-peers");
            std::fs::create_dir(&peers).unwrap();
            identity = identity
                .with_claude_background_jobs(std::sync::Arc::new(
                    NativeClaudeJobReader::for_executable(executable),
                ))
                .with_claude_code_sessions(std::sync::Arc::new(ClaudeCodeSessionRegistry::new(
                    peers,
                )));
        }
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let address = listener.local_addr().unwrap();
        let shutdown = CancellationToken::new();
        let api = collaboration_mcp::collaboration_api_router(
            &collaboration_mcp::CollaborationApiConfig {
                application: (identity).build(),
                service_directory: directory,
                native_definitions: None,
                router_executable_check: std::sync::Arc::new(
                    collaboration_mcp::FixedRouterExecutableRelation(
                        RouterExecutableRelation::Match,
                    ),
                ),
                mcp_token_authenticator: None,
                connectors: None,
                session_read: None,
                concurrent_requests: collaboration_mcp::DEFAULT_CONCURRENT_REQUESTS,
                shutdown: shutdown.clone(),
            },
            collaboration_mcp::CollaborationApiListener::LoopbackTcp {
                allow_switchboard_ticket: true,
                address,
                proxy_authority: None,
            },
        );
        let task = tokio::spawn(collaboration_mcp::serve_collaboration_api(
            listener,
            api,
            shutdown.clone(),
        ));
        // A configured source's one stored URL is the session endpoint's, which serves the
        // inventory and control tools it reads.
        let session_url = format!(
            "http://{address}{}",
            collaboration_client::protocol::SESSION_MCP_PATH
        );
        let recorder = recorded_api_listener::RecordedApiListener::start(
            session_url.clone(),
            shutdown.clone(),
        )
        .await
        .expect("start owned API observer");
        Self {
            _root: root,
            url: recorder.url.clone().expect("TCP fixture publishes a URL"),
            direct_api_url: session_url,
            endpoint,
            shutdown,
            task,
            native,
            database,
            original,
            recorder,
        }
    }

    pub async fn seed_later_page_session(&mut self, session_id: &str) {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(sqlx::sqlite::SqliteConnectOptions::new().filename(&self.database))
            .await
            .unwrap();
        for index in 0..100 {
            sqlx::query("INSERT INTO threads (id,cwd,title,first_user_message,source,thread_source,updated_at_ms,recency_at_ms,archived) VALUES (?,'/source/project','Recent unrelated session','User message','cli','cli',3000,3000,0)")
                .bind(format!("recent-session-{index:03}"))
                .execute(&pool).await.unwrap();
        }
        sqlx::query("INSERT INTO threads (id,cwd,title,first_user_message,source,thread_source,updated_at_ms,recency_at_ms,archived) VALUES (?,'/source/project','Older target session','User message','cli','cli',1000,1000,0)")
            .bind(session_id).execute(&pool).await.unwrap();
        pool.close().await;
        self.original = std::fs::read(&self.database).unwrap();
    }

    pub fn request(&self, name: &str) -> SourceInventoryRequest {
        let registry = RouterConnectionRegistry::parse(&serde_json::json!({"version":1,"routers":[{
            "name":name,"connection":{"kind":"remote","serviceId":self.endpoint.service_id,"mcpUrl":self.url}
        }]}).to_string()).unwrap();
        SourceInventoryRequest {
            source_context: PickerSourceContext::ConfiguredHosted(registry.routers[0].clone()),
            query: SessionsPickerDataQuery {
                root: SessionsPickerRoot::Any,
                provider: SessionsProvider::Any,
                source: SessionsSource::All,
                sort: SessionsSort::Updated,
                search: String::new(),
                include_empty_sessions: false,
            },
            request_generation: 17,
            continuation: None,
        }
    }

    pub fn api_call_count(&self, method: &str) -> usize {
        self.recorder.call_count(method)
    }

    pub fn publish_native_peer(&self, session: &str, directory: &str) {
        self.publish_native_peer_with_status(session, directory, Some("busy"));
    }

    pub fn duplicate_native_peer_claim(&self, process_id: u32) {
        let peers = self._root.path().join("native-peers");
        let original = peers.join(format!("{}.json", std::process::id()));
        let mut peer: serde_json::Value =
            serde_json::from_slice(&std::fs::read(original).unwrap()).unwrap();
        peer["pid"] = serde_json::json!(process_id);
        std::fs::write(
            peers.join(format!("{process_id}.json")),
            serde_json::to_vec(&peer).unwrap(),
        )
        .unwrap();
    }

    pub fn fail_native_jobs_after_history(&self) {
        let directory = self._root.path();
        let output = directory.join("native-output.json");
        let count = directory.join("native-read-count");
        std::fs::write(&count, "0").unwrap();
        node_test_fixture::write_node_fixture(&directory.join("native-list-fixture"), "native-cli-catalogue-agent.ts", &serde_json::json!({"kind":"file","output":{"kind":"path","path":output},"failAfterFirstCount":count})).unwrap();
    }

    pub fn publish_native_peer_with_status(
        &self,
        session: &str,
        directory: &str,
        status: Option<&str>,
    ) {
        let peers = self._root.path().join("native-peers");
        let pid = std::process::id();
        let mut peer = serde_json::json!({
            "pid":pid,"sessionId":session,"cwd":directory,"name":"Real peer fixture",
            "startedAt":1790162100000_i64,"updatedAt":1790162200000_i64,"statusUpdatedAt":1790162200000_i64,
            "kind":"interactive","entrypoint":"cli","peerProtocol":1,"messagingSocketPath":peers.join("peer.sock")
        });
        if let Some(status) = status {
            peer["status"] = serde_json::json!(status);
        }
        std::fs::write(
            peers.join(format!("{pid}.json")),
            serde_json::to_vec(&peer).unwrap(),
        )
        .unwrap();
    }

    pub fn loader(&self) -> crate::source_inventory_request::SourceInventoryLoader {
        session_picker_record_loader(
            None,
            std::path::PathBuf::new(),
            discover_repository_identity(std::path::Path::new("/tmp")),
            None,
        )
    }

    pub async fn finish(self) {
        self.shutdown.cancel();
        self.recorder
            .finish()
            .await
            .expect("settle owned API observer");
        tokio::time::timeout(Duration::from_secs(2), self.task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(
            self.native.accept().unwrap_err().kind(),
            ErrorKind::WouldBlock,
            "stored read must not attach native work"
        );
        assert_eq!(
            std::fs::read(self.database).unwrap(),
            self.original,
            "source reads must preserve catalog bytes"
        );
    }
}
