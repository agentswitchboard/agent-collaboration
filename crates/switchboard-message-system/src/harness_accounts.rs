//! One registered carrier owns the five account calls and their typed answers.
use crate::RegisteredWorkLink;
use central_link_protocol::{
    LinkCallRefusal, MacCall, MacCallKind, MacLinkRpc,
    harness_accounts_mac_rpc::{
        ApplyMachineProfilePolicy, ApplyMachineProfilePolicyReply, ApplyMachineProfilePolicyRpc,
        BeginMachineOnboarding, BeginMachineOnboardingReply, BeginMachineOnboardingRpc,
        CancelMachineOnboarding, CancelMachineOnboardingReply, CancelMachineOnboardingRpc,
        HarnessMachineTarget, SubmitMachineOnboardingEnvelope,
        SubmitMachineOnboardingEnvelopeReply, SubmitMachineOnboardingEnvelopeRpc,
        SyncWorkspaceExtensions, SyncWorkspaceExtensionsReply, SyncWorkspaceExtensionsRpc,
    },
};
use futures_util::future::BoxFuture;
use std::sync::Arc;
use switchboard_central_link::{
    central_call_lane::CentralCallHandle,
    link_lane::{MacCallHandle, RegisteredConnection},
};
use tokio::{sync::watch, task::JoinSet};

#[derive(Clone, PartialEq, Eq)]
pub struct AccountRegistration {
    pub link: RegisteredWorkLink,
    pub target: HarnessMachineTarget,
}

pub struct HarnessAccountCallFault;
pub type Answer<T> = BoxFuture<'static, Result<T, HarnessAccountCallFault>>;

pub trait HarnessAccountCallPort: Send + Sync {
    fn registration(&self, link: Option<AccountRegistration>);
    fn policy(
        &self,
        target: HarnessMachineTarget,
        body: ApplyMachineProfilePolicy,
    ) -> Answer<ApplyMachineProfilePolicyReply>;
    fn begin(
        &self,
        target: HarnessMachineTarget,
        body: BeginMachineOnboarding,
    ) -> Answer<BeginMachineOnboardingReply>;
    fn submit(
        &self,
        target: HarnessMachineTarget,
        body: SubmitMachineOnboardingEnvelope,
    ) -> Answer<SubmitMachineOnboardingEnvelopeReply>;
    fn cancel(
        &self,
        target: HarnessMachineTarget,
        body: CancelMachineOnboarding,
    ) -> Answer<CancelMachineOnboardingReply>;
    fn sync(
        &self,
        target: HarnessMachineTarget,
        body: SyncWorkspaceExtensions,
    ) -> Answer<SyncWorkspaceExtensionsReply>;
}

pub(crate) const KINDS: [MacCallKind; 5] = [
    MacCallKind::ApplyMachineProfilePolicy,
    MacCallKind::BeginMachineOnboarding,
    MacCallKind::SubmitMachineOnboardingEnvelope,
    MacCallKind::CancelMachineOnboarding,
    MacCallKind::SyncWorkspaceExtensions,
];

fn registration(
    central: &CentralCallHandle,
    registered: Option<&RegisteredConnection>,
) -> Option<AccountRegistration> {
    let registered = registered?;
    let link = central.registered_work_link().ok()?;
    if link.connection() != &registered.admitted().connection {
        return None;
    }
    let enrollment = link.enrollment();
    let target = HarnessMachineTarget {
        organization_id: enrollment.organization_id.clone(),
        machine_id: enrollment.machine_id.clone(),
        enrollment_id: enrollment.enrollment_id.clone(),
        router_run_id: registered.router_run().clone(),
    };
    Some(AccountRegistration { link, target })
}

pub(crate) async fn run(
    calls: MacCallHandle,
    central: CentralCallHandle,
    mut registered: watch::Receiver<Option<RegisteredConnection>>,
    port: Arc<dyn HarnessAccountCallPort>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut tasks = JoinSet::new();
    let mut changes = central.subscribe_link_changes();
    let mut current = None;
    loop {
        let live = registration(&central, registered.borrow_and_update().as_ref());
        if live != current {
            port.registration(live.clone());
            current = live;
        }
        tokio::select! {
            biased;
            _=shutdown.wait_for(|stop|*stop)=>break,
            result=registered.changed()=>{if result.is_err(){break;}},
            result=changes.changed()=>{if result.is_err(){break;}},
            Some(_)=tasks.join_next(),if !tasks.is_empty()=>{},
            incoming=calls.next_call()=>{
                let Some(call)=incoming else{break};
                let Some(live)=registration(&central,Some(&call.connection)).filter(|live|Some(live)==current.as_ref()) else{
                    let _=call.answer.refuse(LinkCallRefusal::WrongTarget);
                    continue;
                };
                let port=port.clone();
                tasks.spawn(async move{
                    macro_rules! dispatch {
                        ($request:ident,$rpc:ident,$method:ident)=>{{
                            let target=$request.target;
                            if target!=live.target{let _=call.answer.refuse(LinkCallRefusal::WrongTarget);return;}
                            match port.$method(target.clone(),$request.body).await{
                                Ok(body)=>{let _=call.answer.answer($rpc::reply_to(target,body));}
                                Err(_)=>{let _=call.answer.refuse(LinkCallRefusal::CentralFault);}
                            }
                        }}
                    }
                    match *call.request {
                        MacCall::ApplyMachineProfilePolicy(r)=>dispatch!(r,ApplyMachineProfilePolicyRpc,policy),
                        MacCall::BeginMachineOnboarding(r)=>dispatch!(r,BeginMachineOnboardingRpc,begin),
                        MacCall::SubmitMachineOnboardingEnvelope(r)=>dispatch!(r,SubmitMachineOnboardingEnvelopeRpc,submit),
                        MacCall::CancelMachineOnboarding(r)=>dispatch!(r,CancelMachineOnboardingRpc,cancel),
                        MacCall::SyncWorkspaceExtensions(r)=>dispatch!(r,SyncWorkspaceExtensionsRpc,sync),
                        _=>{let _=call.answer.refuse(LinkCallRefusal::UnknownCall);}
                    }
                });
            }
        }
    }
    port.registration(None);
    tasks.shutdown().await;
}
