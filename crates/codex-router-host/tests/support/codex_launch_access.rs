//! Start the supervisor against the last release's persisted grants and inspect actual requests.
use super::{Host, SERVICE, THREAD, app_follow_up};
use crate::codex_thread_loading::CodexThreadTools;
use acp_client_runtime::McpHttpServer;
use collaboration_contracts::{McpTokenAuthOutcome, SessionMcpTokenAuthenticator};
use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess};
use serde_json::Value;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{path::Path, sync::Arc};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SavedLaunch {
    Legacy,
    RestrictedBeforeModes,
    Restricted,
    Workspace,
    WorkspaceBeforeModes,
}

impl SavedLaunch {
    pub(super) fn access(self) -> RouterAccess {
        match self {
            Self::Restricted | Self::RestrictedBeforeModes => RouterAccess::WriteRestricted,
            Self::Legacy | Self::Workspace | Self::WorkspaceBeforeModes => {
                RouterAccess::WorkspaceWrite
            }
        }
    }

    pub(super) fn mode(self) -> Option<&'static str> {
        (!matches!(
            self,
            Self::WorkspaceBeforeModes | Self::RestrictedBeforeModes
        ))
        .then_some("auto")
    }

    fn has_saved_folders(self) -> bool {
        !matches!(self, Self::Legacy | Self::RestrictedBeforeModes)
    }

    pub(super) async fn start(self, stale: bool, clock: Arc<router_clock::ManualClock>) -> Host {
        let root = tempfile::tempdir_in("/tmp").unwrap();
        self.seed_previous_release(root.path()).await;
        Host::boot(root, stale, clock, "app.sock", self).await
    }

    async fn seed_previous_release(self, dir: &Path) {
        let path = dir.join("provider-operations.sqlite");
        let mut db = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true),
        )
        .await
        .unwrap();
        let all = sqlx::migrate!("../switchboard-session-store/migrations");
        sqlx::migrate::Migrator::with_migrations(
            all.iter()
                .filter(|m| m.version <= 20261229000001)
                .cloned()
                .collect(),
        )
        .run(&mut db)
        .await
        .unwrap();
        let actor =
            serde_json::to_string(&ProviderIdentity::try_human("mac-owner".into()).unwrap())
                .unwrap();
        let policy = serde_json::to_string(&ProviderRequestedPolicy {
            access: self.access(),
        })
        .unwrap();
        let (scratch, roots) = if !self.has_saved_folders() {
            (None, None)
        } else {
            let root = dir.canonicalize().unwrap();
            let scratch = root.join("session-scratch");
            let extra = root.join("extra-root");
            std::fs::create_dir(&scratch).unwrap();
            std::fs::create_dir(&extra).unwrap();
            (
                Some(scratch.to_str().unwrap().to_owned()),
                Some(serde_json::to_string(&[extra]).unwrap()),
            )
        };
        sqlx::query(
            "INSERT INTO provider_session_records(
          target_service_id,target_endpoint_id,target_session_id,working_directory,
          requested_policy_json,created_by_json,approver_json,updated_at_ms,
          requested_mode,scratch_folder,work_roots_json)
          VALUES (?,'codex-local',?,?,?,?,?,1,?,?,?)",
        )
        .bind(SERVICE)
        .bind(THREAD)
        .bind(dir.to_str().unwrap())
        .bind(policy)
        .bind(&actor)
        .bind(&actor)
        .bind(self.mode())
        .bind(scratch)
        .bind(roots)
        .execute(&mut db)
        .await
        .unwrap();
        db.close().await.unwrap();
    }
}

const TOOLS: [&str; 3] = ["session", "coordination", "workspace"];
pub(super) fn thread_tools(root: &Path) -> CodexThreadTools {
    let codex_home = root.join("codex");
    std::fs::create_dir_all(&codex_home).unwrap();
    let mut config = String::new();
    let mut servers = Vec::new();
    for tool in TOOLS {
        config.push_str(&format!(
            "[mcp_servers.agent-router-{tool}]\nurl = \"http://127.0.0.1:19742/mcp/{tool}\"\n"
        ));
        servers.push(McpHttpServer::new(
            format!("router-{tool}"),
            format!("http://127.0.0.1:8080/mcp/{tool}"),
        ));
    }
    std::fs::write(codex_home.join("config.toml"), config).unwrap();
    CodexThreadTools {
        servers,
        codex_home,
    }
}

impl Host {
    pub(super) fn assert_resume(&self, params: &Value) {
        assert_eq!(params["threadId"], THREAD);
        assert_eq!(params["cwd"], self._root.path().to_str().unwrap());
        assert_eq!(params["approvalPolicy"], "on-request");
        assert_eq!(params["approvalsReviewer"], "auto_review");
        assert!(
            params.get("sandbox").is_none(),
            "a raw sandbox replaces the Router profile"
        );
        let (profile, base) = match self.launch.access() {
            RouterAccess::WorkspaceWrite => ("router-workspace-write", ":workspace"),
            RouterAccess::WriteRestricted => ("router-write-restricted", ":read-only"),
        };
        let config = &params["config"];
        assert_eq!(params["permissions"], profile);
        assert_eq!(config["default_permissions"], profile);
        assert_eq!(config[format!("permissions.{profile}.extends")], base);
        assert!(config.get("sandbox_workspace_write").is_none());
        let grants = config[format!("permissions.{profile}.filesystem")]
            .as_object()
            .unwrap();
        let root = self._root.path().canonicalize().unwrap();
        let extra = root.join("extra-root");
        let scratch = root.join("session-scratch");
        if self.launch.has_saved_folders() {
            assert_eq!(grants[scratch.to_str().unwrap()], "write");
        }
        match self.launch {
            SavedLaunch::Restricted | SavedLaunch::RestrictedBeforeModes => {
                assert!(!grants.contains_key(extra.to_str().unwrap()));
                assert!(!grants.contains_key(root.to_str().unwrap()));
                assert!(!grants.contains_key(self._root.path().to_str().unwrap()));
                assert!(!grants.contains_key(":workspace"));
            }
            SavedLaunch::Workspace | SavedLaunch::WorkspaceBeforeModes => {
                assert_eq!(
                    config["shell_environment_policy.set.TMPDIR"],
                    scratch.to_str().unwrap()
                );
                if self.launch == SavedLaunch::Workspace {
                    assert_eq!(grants[extra.to_str().unwrap()], "write");
                }
            }
            SavedLaunch::Legacy => {}
        }
        let servers = config["mcp_servers"]
            .as_object()
            .expect("Codex thread servers");
        assert_eq!(servers.len(), 6);
        for tool in TOOLS {
            let server = &servers[&format!("router-{tool}")];
            assert_eq!(server["url"], format!("http://127.0.0.1:8080/mcp/{tool}"));
            assert_eq!(server["required"], true);
            assert_eq!(server["default_tools_approval_mode"], "approve");
            assert_eq!(servers[&format!("agent-router-{tool}")]["enabled"], false);
            let bearer = server["http_headers"]["Authorization"]
                .as_str()
                .and_then(|v| v.strip_prefix("Bearer "))
                .expect("missing session credential");
            assert_eq!(
                self.tokens.authenticate(bearer),
                McpTokenAuthOutcome::Authenticated(self.target.clone())
            );
        }
    }
}

#[tokio::test]
async fn prior_release_access_and_router_tools_survive_native_resume_and_turn_start() {
    for launch in [
        SavedLaunch::Restricted,
        SavedLaunch::RestrictedBeforeModes,
        SavedLaunch::Workspace,
        SavedLaunch::WorkspaceBeforeModes,
    ] {
        let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
        let host = launch.start(false, clock).await;
        let mut peer = host.restore(false, 1).await;
        app_follow_up(&host, &mut peer, "default", "low").await;
        host.supervisor.shutdown().await.unwrap();
    }
}
