//! Transaction and transport doubles for the remote-create dispatcher.
use crate::{
    ApprovalAlarmPublication, ApprovalDeliveryTransport, ApprovalTransactionFailure,
    ApprovalTransactionFuture, CommittedApprovalApply, OrganizationApprovalTransactions,
    OrganizationSessionTransactions, SessionApplyFailure, SessionApplyFuture, SessionApplyResult,
    SessionApplySuccess, SessionEntropyUnavailable,
    approval_delivery::{ApprovalMacCall, SelectedApprovalSocket},
    composition_test_store::{CompositionStore, TestLoan},
};
use central_link_protocol::{
    CentralCallReply, MacCallAddress, MacCallDeliveryKey,
    approval_rpc::ApprovalHolderTarget,
    session_create_rpc::{CreateSessionTarget, ExecuteCreateSession, RemoteProviderEndpoint},
};
use central_storage::StoreFailure;
use collaboration_central_core::{
    LinkCallCompletion, RemoteCreateExecuteFuture, RemoteCreateLookupFuture,
    RemoteCreateMacTransport,
};
use fleet_approvals::CommittedApprovalNotice;
use fleet_identity_protocol::{EnrollmentId, OrganizationId, RegisterFleetSessionReply};
use fleet_rpc::CallFailure;
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use workspace_ids::{ApprovalRequestId, MachineId};

#[derive(Clone)]
pub(super) struct StoreTx {
    store: Arc<CompositionStore>,
    pub(super) answer_lost: Arc<AtomicBool>,
}

impl StoreTx {
    pub(super) fn new(store: Arc<CompositionStore>) -> Self {
        Self {
            store,
            answer_lost: Arc::default(),
        }
    }
}

impl OrganizationSessionTransactions for StoreTx {
    type Transaction<'connection> = TestLoan;

    fn apply(
        &self,
        _admitted_organization: OrganizationId,
        dispatch: impl for<'loan, 'connection> FnOnce(
            &'loan mut Self::Transaction<'connection>,
        ) -> SessionApplyFuture<'loan>
        + Send
        + 'static,
    ) -> impl Future<Output = SessionApplyResult> + Send {
        let store = Arc::clone(&self.store);
        let answer_lost = Arc::clone(&self.answer_lost);
        async move {
            let mut loan = store.loan().await;
            let result = dispatch(&mut loan).await;
            if answer_lost.swap(false, Ordering::SeqCst) {
                // Drop the uncommitted loan only after a successful registration
                // has staged its grant. The dispatcher cannot know the outcome.
                assert!(matches!(&result, Ok(SessionApplySuccess::Answered(reply))
                    if matches!(reply.as_ref(), CentralCallReply::RegisterFleetSession(envelope)
                        if matches!(envelope.body, RegisterFleetSessionReply::Registered { .. }))));
                return Err(SessionApplyFailure::Store(StoreFailure::AnswerLost));
            }
            if result.is_ok() {
                loan.commit().await;
            }
            result
        }
    }
}

impl OrganizationApprovalTransactions for StoreTx {
    type Transaction<'connection> = TestLoan;

    fn apply_approval<Output: Send + 'static>(
        &self,
        _organization: OrganizationId,
        _alarm: ApprovalAlarmPublication,
        apply: impl for<'loan, 'connection> FnOnce(
            &'loan mut Self::Transaction<'connection>,
        ) -> ApprovalTransactionFuture<'loan, Output>
        + Send
        + 'static,
    ) -> impl Future<Output = Result<CommittedApprovalApply<Output>, ApprovalTransactionFailure>> + Send
    {
        let store = Arc::clone(&self.store);
        async move {
            let mut loan = store.loan().await;
            let output = apply(&mut loan)
                .await
                .map_err(ApprovalTransactionFailure::RolledBack)?;
            loan.commit().await;
            Ok(CommittedApprovalApply {
                output,
                publication_failure: None,
            })
        }
    }
}

pub(super) struct DummyApprovalTransport;

impl ApprovalDeliveryTransport for DummyApprovalTransport {
    fn observe(&self, _observation: fleet_contracts::CentralObservation) {}

    fn rounds_for(
        &self,
        _: &MacCallAddress,
        _: Option<&MacCallDeliveryKey>,
    ) -> Option<Arc<crate::SocketApprovalRounds>> {
        None
    }
    fn rounds_for_machine(
        &self,
        _: &collaboration_central_core::ValidatedMachineConnection,
    ) -> Option<Arc<crate::SocketApprovalRounds>> {
        None
    }
    fn wait_for_retry(&self) -> LinkCallCompletion {
        panic!("offline fixture cannot retry")
    }
    fn offer_notice(
        &self,
        _notice: CommittedApprovalNotice,
        _: crate::ApprovalTry,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<ApprovalMacCall<crate::NoticeAnswer>, CallFailure>>
                + Send
                + 'static,
        >,
    > {
        Box::pin(async { Err(CallFailure::NeverReached) })
    }

    fn select(
        &self,
        _target: ApprovalHolderTarget,
        _request_id: ApprovalRequestId,
        _: crate::ApprovalTry,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<ApprovalMacCall<SelectedApprovalSocket>, CallFailure>>
                + Send
                + 'static,
        >,
    > {
        Box::pin(async { Err(CallFailure::NeverReached) })
    }

    fn reclaim_mac_call(
        &self,
        _address: MacCallAddress,
        _item: MacCallDeliveryKey,
    ) -> LinkCallCompletion {
        Box::pin(async {})
    }
}

pub(super) fn fill_secret(bytes: &mut [u8; 32]) -> Result<(), SessionEntropyUnavailable> {
    static NEXT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(1);
    let seed = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    bytes.fill(seed);
    Ok(())
}

type ScriptedCreateFn = Box<
    dyn Fn(CreateSessionTarget, ExecuteCreateSession) -> RemoteCreateExecuteFuture<'static>
        + Send
        + Sync,
>;

pub(super) struct ScriptedRemoteCreateTransport {
    pub(super) enrollment: EnrollmentId,
    pub(super) on_execute: Mutex<Option<ScriptedCreateFn>>,
}

impl RemoteCreateMacTransport for ScriptedRemoteCreateTransport {
    fn execute_session_call(
        &self,
        _call: central_link_protocol::MacCall,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<central_link_protocol::MacCallReply, fleet_rpc::CallFailure>>
                + Send
                + '_,
        >,
    > {
        panic!("unexpected non-create call")
    }
    fn target_enrollment_for_create<'call>(
        &'call self,
        _organization_id: &'call OrganizationId,
        _target_machine_id: &'call MachineId,
    ) -> RemoteCreateLookupFuture<'call> {
        let enrollment = self.enrollment.clone();
        Box::pin(async move { Ok((enrollment, central_link_protocol::MacVocabulary::CURRENT)) })
    }

    fn execute_create_session<'call>(
        &'call self,
        target: CreateSessionTarget,
        request: ExecuteCreateSession,
    ) -> RemoteCreateExecuteFuture<'call> {
        let callback = self
            .on_execute
            .lock()
            .unwrap()
            .take()
            .expect("scripted execute callback");
        callback(target, request)
    }
}

pub(super) fn fixture_provider_endpoint() -> RemoteProviderEndpoint {
    RemoteProviderEndpoint {
        service_id: "019a0000-0000-7000-8000-00000000b101".to_owned(),
        endpoint_id: "claude-local".to_owned(),
    }
}
