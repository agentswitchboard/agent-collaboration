use crate::{
    ceremony_state::Ceremonies,
    discovery_state::Discovery,
    ports::{AccountEnrollment, ProfileSignIn},
    projection_state::SyncQueue,
    service::Service,
    wire_mapping::harness,
};
use central_link_protocol::{
    harness_accounts_mac_rpc::{
        ApplyMachineProfilePolicy, ApplyMachineProfilePolicyRefusal,
        ApplyMachineProfilePolicyReply, BeginMachineOnboarding, BeginMachineOnboardingReply,
        CancelMachineOnboarding, CancelMachineOnboardingReply, HarnessMachineTarget,
        SubmitMachineOnboardingEnvelope, SubmitMachineOnboardingEnvelopeReply,
        SyncWorkspaceExtensions, SyncWorkspaceExtensionsReply,
    },
    person_link_rpc::{CreditUsagePolicyWire, SetMachineProfilePolicy},
};
use router_clock::RuntimeClock;
use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, AccountProfileStorePort, AdapterPortError,
    CreditUsagePolicy, WeeklyQuotaFloorBps,
};
use switchboard_credential_custody::MachineHandoffSigningKey;
use switchboard_message_system::{
    CentralWorkPort,
    harness_accounts::{
        AccountRegistration, Answer, HarnessAccountCallFault as Fault, HarnessAccountCallPort,
    },
};
use tokio::sync::{Notify, watch};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
#[derive(Clone)]
pub struct AccountLink(pub(crate) Arc<Service>);

impl AccountLink {
    pub fn new(
        accounts: Arc<dyn ProfileSignIn>,
        enrollment: AccountEnrollment,
        root: PathBuf,
        identity: Arc<MachineHandoffSigningKey>,
        clock: Arc<dyn RuntimeClock>,
        entropy: fn() -> Result<[u8; 10], AdapterPortError>,
    ) -> Self {
        Self(Arc::new(Service {
            accounts,
            machine: enrollment.machine,
            owner: enrollment.owner,
            organization_id: enrollment.organization_id,
            enrollment_id: enrollment.enrollment_id,
            root,
            ceremonies: Ceremonies::default(),
            identity,
            clock,
            entropy,
            central: OnceLock::new(),
            registered: watch::channel(None).0,
            ready: watch::channel(None).0,
            key_registered: watch::channel(None).0,
            wake: Notify::new(),
            snapshot_faults: Default::default(),
            #[cfg(test)]
            completed_publication_passes: std::sync::atomic::AtomicUsize::new(0),
            tasks: TaskTracker::new(),
            shutdown: CancellationToken::new(),
            discovery: Discovery::default(),
            sync_queue: SyncQueue::default(),
        }))
    }
    /// Read the publisher's outstanding failures without triggering another attempt.
    pub fn reporter_fault(&self, harness: Option<AccountHarnessKind>) -> Option<String> {
        let faults = self
            .0
            .snapshot_faults
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let reasons = faults
            .iter()
            .filter(|(kind, _)| harness.is_none_or(|wanted| wanted == **kind))
            .map(|(kind, reason)| format!("{} {reason}", kind.display_name()))
            .collect::<Vec<_>>();
        (!reasons.is_empty()).then(|| reasons.join(", "))
    }
    pub fn attach(&self, port: CentralWorkPort, stop: CancellationToken) {
        if self.0.central.set(port).is_err() {
            return;
        }
        let service = self.0.clone();
        self.0.tasks.spawn(async move {
            tokio::select! {
                ()=stop.cancelled()=>{},
                ()=service.shutdown.cancelled()=>{},
                ()=service.clone().publish_loop()=>{},
            }
            service.shutdown.cancel();
            service.tasks.close();
        });
    }
    pub async fn shutdown(&self) {
        self.0.shutdown.cancel();
        self.0.tasks.close();
        self.0.tasks.wait().await;
    }
    pub fn changed(&self) {
        self.0.wake.notify_one();
    }
    pub fn commands(
        &self,
        profile: AccountProfileId,
        workspace: workspace_ids::WorkspaceId,
        names: Vec<String>,
    ) {
        self.0
            .discovery
            .observe(profile, workspace, names, self.0.now());
        self.changed();
    }
}

impl Service {
    fn check(&self, target: &HarnessMachineTarget) -> Result<(), Fault> {
        if self.shutdown.is_cancelled()
            || self.central.get().is_none()
            || !self
                .registered
                .borrow()
                .as_ref()
                .is_some_and(|r| &r.target == target)
        {
            Err(Fault)
        } else {
            Ok(())
        }
    }
    async fn apply(
        &self,
        patch: SetMachineProfilePolicy,
    ) -> Result<ApplyMachineProfilePolicyReply, Fault> {
        use ApplyMachineProfilePolicyRefusal as Denied;
        use ApplyMachineProfilePolicyReply::{Accepted, Refused};
        let id = AccountProfileId::try_from(String::from(patch.profile_id)).map_err(|_| Fault)?;
        let store = self.accounts.store();
        let kind = harness(patch.harness);
        if patch.machine_id != self.machine
            || !store
                .load_profile(id)
                .await
                .map_err(|_| Fault)?
                .is_some_and(|p| p.owner_person_id == self.owner && p.harness == kind)
        {
            return Ok(Refused {
                reason: Denied::ProfileNotFound {},
            });
        }
        if kind == AccountHarnessKind::Cursor && patch.weekly_quota_floor_bps.flatten().is_some() {
            return Ok(Refused {
                reason: Denied::CursorFloorUnsupported {},
            });
        }
        let Ok(floor) = patch
            .weekly_quota_floor_bps
            .map(|f| f.map(WeeklyQuotaFloorBps::try_from).transpose())
            .transpose()
        else {
            return Ok(Refused {
                reason: Denied::InvalidWeeklyQuotaFloor {},
            });
        };
        let policy = patch.credit_policy.map(|p| match p {
            CreditUsagePolicyWire::Allow => CreditUsagePolicy::Allow,
            CreditUsagePolicyWire::Disallow => CreditUsagePolicy::Disallow,
        });
        store
            .set_profile_policy(id, policy, floor, self.now())
            .await
            .map_err(|_| Fault)?;
        self.wake.notify_one();
        Ok(Accepted {})
    }
}

impl HarnessAccountCallPort for AccountLink {
    fn registration(&self, link: Option<AccountRegistration>) {
        let live = link.filter(|r| {
            r.target.machine_id == self.0.machine
                && r.target.organization_id.as_str() == self.0.organization_id
                && r.target.enrollment_id.as_str() == self.0.enrollment_id
        });
        self.0.registered.send_if_modified(|current| {
            if current == &live {
                false
            } else {
                *current = live;
                true
            }
        });
    }
    fn policy(
        &self,
        target: HarnessMachineTarget,
        body: ApplyMachineProfilePolicy,
    ) -> Answer<ApplyMachineProfilePolicyReply> {
        let service = self.0.clone();
        Box::pin(async move {
            service.check(&target)?;
            service.apply(body.policy).await
        })
    }
    fn begin(
        &self,
        target: HarnessMachineTarget,
        body: BeginMachineOnboarding,
    ) -> Answer<BeginMachineOnboardingReply> {
        let service = self.0.clone();
        Box::pin(async move {
            service.check(&target)?;
            service.begin(body)
        })
    }
    fn submit(
        &self,
        target: HarnessMachineTarget,
        body: SubmitMachineOnboardingEnvelope,
    ) -> Answer<SubmitMachineOnboardingEnvelopeReply> {
        let service = self.0.clone();
        Box::pin(async move {
            service.check(&target)?;
            service.ceremonies.submit(body.envelope, service.now())
        })
    }
    fn cancel(
        &self,
        target: HarnessMachineTarget,
        body: CancelMachineOnboarding,
    ) -> Answer<CancelMachineOnboardingReply> {
        let service = self.0.clone();
        Box::pin(async move {
            service.check(&target)?;
            service.ceremonies.cancel(body.ceremony_id, service.now())
        })
    }
    fn sync(
        &self,
        target: HarnessMachineTarget,
        body: SyncWorkspaceExtensions,
    ) -> Answer<SyncWorkspaceExtensionsReply> {
        let service = self.0.clone();
        Box::pin(async move {
            service.check(&target)?;
            service.sync_bundle(body).await
        })
    }
}
