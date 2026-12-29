use crate::session_owner_ingress::SessionOwnerIngress;
use collaboration_protocol::ProviderBindingIdentity;
#[cfg(any(test, feature = "test-support"))]
use core::HarnessConnectionTestSupport;
use std::sync::{Arc, OnceLock};
use switchboard_harness_controller::external_provider_supervisor::{
    self as core, HarnessConnection,
};
use tokio_util::sync::CancellationToken;
pub(crate) trait HostConnection: HarnessConnection {
    fn attach_approval_custody(
        &self,
        attachment: acp_client_runtime::approval_bridge::AcpApprovalCustodyAttachment,
    );
}
pub(super) type ApprovalInstaller = Arc<
    OnceLock<
        Arc<
            dyn Fn(&Arc<dyn HostConnection>, &crate::session_owner_door::SessionOwnerDoor)
                + Send
                + Sync,
        >,
    >,
>;
impl ExternalProviderBinding {
    /// What happens on this worker is told to its account.
    pub(crate) fn bind_account(
        &mut self,
        accounts: &Arc<crate::HarnessAccountsRuntime>,
        harness: switchboard_account_contracts::AccountHarnessKind,
        id: switchboard_account_contracts::AccountProfileId,
        epoch: switchboard_account_contracts::DoorEpoch,
    ) {
        let weak = Arc::downgrade(accounts);
        let at_start = weak.clone();
        let at_turn_end = weak.clone();
        self.account_reports = Some(core::account_doors::AccountReports {
            turn_ended: Arc::new(move || {
                if let Some(accounts) = at_turn_end.upgrade() {
                    let reason = switchboard_account_controller::UsageReadReason::Work;
                    accounts.controller().want_usage_read(id, harness, reason);
                }
            }),
            begin: Box::new(move || Some(at_start.upgrade()?.controller().sign_in_count(id))),
            refused: Box::new(move |count| {
                let weak = weak.clone();
                Box::pin(async move {
                    weak.upgrade()?
                        .controller()
                        .login_refused(id, epoch, count)
                        .await
                        .ok()
                        .flatten()
                })
            }),
        });
    }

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
        )
        .with_account_reports(self.account_reports);
        #[cfg(any(test, feature = "test-support"))]
        let binding = binding.with_test_support(self.test_support);
        #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
        let binding = binding.with_work_observer(self.work_observer);
        binding
    }
}
pub struct ExternalProviderBinding {
    account_reports: Option<core::account_doors::AccountReports>,
    pub(crate) profile: Option<ProfileLaunch>,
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
            account_reports: None,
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
    #[cfg(test)]
    pub(crate) async fn stop_for_test(&self) {
        self.connection.shutdown().await;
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
