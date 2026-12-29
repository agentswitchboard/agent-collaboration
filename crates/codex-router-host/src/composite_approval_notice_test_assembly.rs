//! Test assembly for `CompositeApprovalNoticeDeliveryPort`: takes ONLY the real parts'
//! inputs (Codex route, terminal registry folder, peer writer) and calls the same
//! `CompositeApprovalNoticeDeliveryPort::assemble` as the production Host (`new`).

use std::{
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Weak},
};

use acp_provider_adapters::antigravity_profile_adapter::{
    AntigravityCliPort, Probe, Usage, UsageBucket,
};
use claude_code_peer_messaging::{ClaudeCodePeerSocket, ClaudeCodeSessionRegistry};
use codex_router_antigravity_pool::{AntigravityAccountPool, DoorEpoch, PoolError};
use codex_router_state::{
    antigravity_accounts::{
        AntigravityAccountId, AntigravityAccountLabel, AntigravityProfileHome, EnrolledPrincipal,
    },
    provider_proxy_database_path,
    sqlite::AsyncSqliteStateStore,
};
use collaboration_protocol::{EndpointId, EndpointRef, UuidIdentity};
use collaboration_runtime::{
    CodexAppServerDeliveryRoute, EndpointDirectory, NativeControlBackend, NativeGenerationGate,
    UnmaterializedThreadHolder,
};
use router_clock::RuntimeClock;
use switchboard_message_custody::fallback_nudge::FallbackNudgePort;
use switchboard_message_system::approval_notice_driver::ApprovalNoticeDeliveryPort;
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use uuid::Uuid;
use workspace_ids::MachineId;

use super::{ApprovalNoticeAssembly, CompositeApprovalNoticeDeliveryPort};
use crate::{
    ExternalProviderBinding, ExternalProviderSupervisor, LiveSessionOwnershipCheck,
    claude_peer_notice_delivery::ClaudePeerMessageWriter,
    external_provider_supervisor::{
        AccountDoorStarter, NoticeCredentials, ProfileLaunch, StartedAccountDoor,
    },
};

/// Real parts' inputs for assembling `CompositeApprovalNoticeDeliveryPort` in tests.
pub struct CompositeApprovalNoticeTestConfig {
    pub machine: MachineId,
    pub credentials: NoticeCredentials,
    pub supervisor: Arc<ExternalProviderSupervisor>,
    pub store: Weak<Mutex<ProviderOperationStore>>,
    pub ownership: Arc<dyn LiveSessionOwnershipCheck>,
    pub pauses: Option<Arc<dyn crate::NoticeDeliveryPauses>>,
    /// Real Codex route + endpoint. When `None`, defaults to a real unactivated
    /// `CodexAppServerDeliveryRoute` (no Codex app-server running).
    pub codex: Option<(Arc<CodexAppServerDeliveryRoute>, EndpointRef)>,
    /// Real `~/.claude/sessions`-style registry directory on disk.
    pub claude_registry_dir: PathBuf,
    /// Optional peer message writer; defaults to the real `ClaudeCodePeerSocket`.
    pub claude_writer: Option<Arc<dyn ClaudePeerMessageWriter>>,
    pub fallback: Option<Arc<dyn FallbackNudgePort>>,
}

fn default_unactivated_codex_route()
-> Result<(Arc<CodexAppServerDeliveryRoute>, EndpointRef), String> {
    let service_id = UuidIdentity::try_from("00000000-0000-4000-8000-000000000001".to_owned())
        .map_err(|err| format!("default service id: {err:?}"))?;
    let endpoint_id = EndpointId::try_from("codex-local".to_owned())
        .map_err(|err| format!("default endpoint id: {err:?}"))?;
    let endpoint = EndpointRef {
        service_id: service_id.clone(),
        endpoint_id,
    };
    let directory = EndpointDirectory::new(service_id.clone());
    let route = Arc::new(CodexAppServerDeliveryRoute::new(
        service_id,
        directory,
        NativeControlBackend {
            account: None,
            endpoint: endpoint.clone(),
            gate: NativeGenerationGate::default(),
            codex_home: PathBuf::new(),
        },
        Arc::new(UnmaterializedThreadHolder::new()),
    ));
    Ok((route, endpoint))
}

/// Builds the real `CompositeApprovalNoticeDeliveryPort` through the same `assemble` function
/// that `CompositeApprovalNoticeDeliveryPort::new` uses in production.
pub fn composite_approval_notice_delivery_port_for_test(
    config: CompositeApprovalNoticeTestConfig,
) -> Result<Arc<dyn ApprovalNoticeDeliveryPort>, String> {
    let (codex_route, codex_endpoint) = match config.codex {
        Some(pair) => pair,
        None => default_unactivated_codex_route()?,
    };
    let claude_sessions = Arc::new(ClaudeCodeSessionRegistry::new(
        config.claude_registry_dir.clone(),
    ));
    let claude_writer = config
        .claude_writer
        .unwrap_or_else(|| Arc::new(ClaudeCodePeerSocket::new(config.claude_registry_dir)));
    let clock = config.supervisor.clock();
    Ok(Arc::new(CompositeApprovalNoticeDeliveryPort::assemble(
        ApprovalNoticeAssembly {
            machine: Some(config.machine),
            credentials: config.credentials,
            codex_route,
            codex_endpoint,
            claude_sessions,
            claude_writer,
            provider_supervisor: Some(config.supervisor),
            provider_store: Some(config.store),
            ownership: Some(config.ownership),
            fallback: config.fallback,
            clock,
            pauses: config.pauses,
        },
    )))
}

struct FixtureAntigravityCli;

impl AntigravityCliPort for FixtureAntigravityCli {
    fn status<'a>(&'a self, home: &'a Path) -> Probe<'a, Option<String>> {
        Box::pin(async move {
            Ok(home
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned))
        })
    }

    fn usage<'a>(&'a self, _: &'a Path) -> Probe<'a, Usage> {
        Box::pin(async {
            let bucket = |id: &str| {
                Some(vec![UsageBucket {
                    id: id.to_owned(),
                    window: "weekly".to_owned(),
                    remaining_fraction: 0.9,
                    reset_time: None,
                    disabled: false,
                }])
            };
            Ok(Usage {
                gemini: bucket("gemini"),
                third_party: bucket("claude"),
            })
        })
    }
}

struct UnrestartableFixtureDoor;

impl AccountDoorStarter for UnrestartableFixtureDoor {
    fn start_account_door(
        &self,
        _account_id: Uuid,
        _door_epoch: DoorEpoch,
    ) -> Pin<Box<dyn Future<Output = Result<StartedAccountDoor, PoolError>> + Send + '_>> {
        Box::pin(async { Err(PoolError::Unavailable) })
    }
}

/// Attaches a single registered Antigravity account profile under `root` to `binding` so
/// integration fixtures can create and wake real Antigravity sessions with a pinned account.
pub async fn attach_single_antigravity_profile_for_test(
    binding: &mut ExternalProviderBinding,
    root: &Path,
    clock: Arc<dyn RuntimeClock>,
) -> Result<(), String> {
    let profile_dir = root.join("fixture-agy");
    std::fs::create_dir_all(&profile_dir).map_err(|err| format!("create profile dir: {err}"))?;
    let state = AsyncSqliteStateStore::open(&provider_proxy_database_path(root))
        .await
        .map_err(|err| format!("open state store: {err}"))?;
    let id = AntigravityAccountId::new(clock.utc_now())
        .map_err(|err| format!("antigravity account id: {err}"))?;
    let label = AntigravityAccountLabel::parse("fixture-agy")
        .map_err(|err| format!("antigravity label: {err}"))?;
    let home = AntigravityProfileHome::parse(&profile_dir)
        .map_err(|err| format!("antigravity home: {err}"))?;
    let principal = EnrolledPrincipal::from_status("fixture-agy")
        .map_err(|err| format!("antigravity principal: {err}"))?;
    state
        .register_antigravity_account(id, &label, &home, &principal, clock.utc_now())
        .await
        .map_err(|err| format!("register antigravity account: {err}"))?;
    let revision = state
        .read_auth_fence(id)
        .await
        .map_err(|err| format!("read auth fence: {err}"))?
        .revision;
    let pool =
        AntigravityAccountPool::open(root.to_path_buf(), clock, Arc::new(FixtureAntigravityCli))
            .await
            .map_err(|err| format!("open antigravity pool: {err:?}"))?;
    binding.profile = Some(ProfileLaunch {
        pool,
        id: id.uuid(),
        revision,
        starter: Arc::new(UnrestartableFixtureDoor),
    });
    Ok(())
}
