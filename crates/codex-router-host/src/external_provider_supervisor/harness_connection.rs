use crate::session_owner_ingress::SessionOwnerIngress;
use collaboration_protocol::ProviderBindingIdentity;
#[cfg(any(test, feature = "test-support"))]
use core::HarnessConnectionTestSupport;
use std::sync::{Arc, OnceLock};
use switchboard_harness_controller::external_provider_supervisor::{
    self as core, HarnessConnection,
};
use tokio_util::sync::CancellationToken;
#[derive(Clone)]
pub(crate) struct HostApprovalAttachment {
    pub codex: Option<codex_app_server_harness::runtime::ApprovalAttachment>,
    pub acp: acp_client_runtime::approval_bridge::AcpApprovalCustodyAttachment,
    pub claude_sdk: Option<claude_sdk_harness::ClaudeSdkApprovalAttachment>,
}
impl From<acp_client_runtime::approval_bridge::AcpApprovalCustodyAttachment>
    for HostApprovalAttachment
{
    fn from(acp: acp_client_runtime::approval_bridge::AcpApprovalCustodyAttachment) -> Self {
        Self {
            acp,
            codex: None,
            claude_sdk: None,
        }
    }
}
pub(crate) trait HostConnection: HarnessConnection {
    fn attach_approval_custody(&self, attachment: HostApprovalAttachment);
}
type InstallApprovals =
    dyn Fn(&Arc<dyn HostConnection>, &crate::session_owner_door::SessionOwnerDoor) + Send + Sync;
pub(super) type ApprovalInstaller = Arc<OnceLock<Arc<InstallApprovals>>>;
impl ExternalProviderBinding {
    pub(super) fn into_controller(
        self,
        approvals: ApprovalInstaller,
        boot: Option<core::account_doors::PoolBoot>,
    ) -> core::ExternalProviderBinding {
        let connection = self.connection.clone();
        let binding = core::ExternalProviderBinding::new(
            self.identity,
            self.connection,
            self.ingress,
            self.retirement,
            self.profile
                .map(|profile| Arc::new(profile) as Arc<dyn core::account_doors::DoorProfile>),
            boot,
            Arc::new(move |owners| {
                if let Some(install) = approvals.get() {
                    install(&connection, owners);
                }
            }),
        );
        #[cfg(any(test, feature = "test-support"))]
        let binding = binding.with_test_support(self.test_support);
        #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
        let binding = binding.with_work_observer(self.work_observer);
        binding
    }
}
pub struct ExternalProviderBinding {
    pub(crate) profile: Option<ProfileLaunch>,
    pub(crate) claude: Option<super::ClaudeManagedBoot>,
    pub(super) identity: ProviderBindingIdentity,
    pub(super) connection: Arc<dyn HostConnection>,
    pub(super) retirement: CancellationToken,
    pub(super) ingress: Arc<SessionOwnerIngress>,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) test_support: HarnessConnectionTestSupport,
    #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
    pub(super) work_observer: Arc<dyn crate::session_owner_work_observation::WorkObservationSink>,
}

impl ExternalProviderBinding {
    pub(crate) fn new(
        identity: ProviderBindingIdentity,
        connection: Arc<dyn HostConnection>,
        retirement: CancellationToken,
        ingress: Arc<SessionOwnerIngress>,
        #[cfg(any(test, feature = "test-support"))] test_support: HarnessConnectionTestSupport,
        #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
        work_observer: Arc<dyn crate::session_owner_work_observation::WorkObservationSink>,
    ) -> Self {
        Self {
            profile: None,
            claude: None,
            identity,
            connection,
            retirement,
            ingress,
            #[cfg(any(test, feature = "test-support"))]
            test_support,
            #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
            work_observer,
        }
    }
}

use codex_router_antigravity_pool::{AntigravityAccountPool, DoorEpoch, PoolError};
use std::pin::Pin;
use uuid::Uuid;
pub(crate) type StartedAccountDoor =
    Box<dyn FnOnce(ProviderBindingIdentity) -> ExternalProviderBinding + Send>;

pub(crate) trait AccountDoorStarter: Send + Sync + 'static {
    fn start_account_door(
        &self,
        account_id: Uuid,
        door_epoch: DoorEpoch,
    ) -> Pin<Box<dyn Future<Output = Result<StartedAccountDoor, PoolError>> + Send + '_>>;
}

#[derive(Clone)]
pub(crate) struct ProfileLaunch {
    pub(crate) pool: Arc<AntigravityAccountPool>,
    pub(crate) id: Uuid,
    pub(crate) revision: i64,
    pub(crate) starter: Arc<dyn AccountDoorStarter>,
}

use core::local_protocol_connection::{ControlMethods, LocalProtocolConnection};
impl HostConnection for LocalProtocolConnection<HostApprovalAttachment> {
    fn attach_approval_custody(&self, attachment: HostApprovalAttachment) {
        self.attach(attachment);
    }
}

impl ExternalProviderBinding {
    pub(crate) fn native_codex(
        identity: ProviderBindingIdentity,
        gate: collaboration_runtime::NativeGenerationGate,
        servers: &[acp_client_runtime::McpHttpServer],
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> Self {
        use crate::host_request_policy::HostRequestPolicy;
        use codex_app_server_harness::{CodexAppServerHarnessProvider, runtime as native};
        use native::{CodexRuntimeControls as Controls, PromptPrepareError};
        let legacy = gate.clone();
        let inputs = native::native_inputs(
            Arc::new(native::GateLookup(move || {
                let child = gate.acquire().ok()?;
                Some(native::NativeChild {
                    epoch: child.epoch(),
                    socket_path: child.backend_path().to_owned(),
                    retirement: child.retirement(),
                })
            })),
            Arc::new(move |thread, turn| legacy.has_live_turn(thread, turn)),
            clock,
            servers
                .iter()
                .map(|server| (server.name.clone(), server.url.clone())),
        );
        let ingress = Arc::new(SessionOwnerIngress::default());
        let policy = Arc::new(HostRequestPolicy(ingress.clone()));
        let retirement = CancellationToken::new();
        let controls = Arc::new(ControlMethods {
            provider: Controls::new(inputs.clone()),
            fork: Controls::fork_session,
            discard: Controls::discard_fork,
            delete: Controls::delete_ephemeral_fork,
            ask: Controls::run_ephemeral_side_question,
        });
        let connection = LocalProtocolConnection::<HostApprovalAttachment>::new(
            move |tasks, attachments| {
                Arc::new(CodexAppServerHarnessProvider::new(
                    inputs.clone(),
                    policy.clone(),
                    Arc::new(move |owner| {
                        let attachment = attachments.get()?;
                        let bindings = attachment.acp.clone();
                        Some(attachment.codex.as_ref()?.scope(
                            owner,
                            Arc::new(move |session| bindings.local_session_binding(session)),
                        ))
                    }),
                    tasks,
                ))
            },
            codex_app_server_harness::capabilities,
            |input| {
                native::prepare_prompt(input).map_err(|error| {
                    use core::PromptSelectionRefusal::{InvalidSelection, Unsupported};
                    let (kind, message) = match error {
                        PromptPrepareError::InvalidSelection(text) => (InvalidSelection, text),
                        PromptPrepareError::Unsupported(text) => (Unsupported, text),
                    };
                    core::PromptRefusal::Selection { kind, message }
                })
            },
            retirement.clone(),
        )
        .with_controls(controls);
        Self::new(
            identity,
            Arc::new(connection),
            retirement,
            ingress,
            #[cfg(any(test, feature = "test-support"))]
            Default::default(),
            #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
            acp_client_runtime::work_call_observation::host_work_observation_sink(),
        )
    }
}
