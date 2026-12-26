//! Authenticate typed link calls before delegating them to their registered owner.
#[cfg(feature = "test-support")]
use crate::FixtureApprovalDecision;
mod session_action;
use crate::{
    CentralCallWork, CentralLinkDispatcher, LinkCallCompletion, MachineLinkRequestAuthority,
    TypedCallCarrier, WorkspaceRuntime,
};
use central_link_protocol::{
    CentralCall, CentralCallReply, CentralLinkRpc, LinkCallRefusal, MacCallReply, MacLinkRpc,
    TypedCallResult, approval_rpc::RegisterRunReply,
};
use central_storage::StoreFailure;
use fleet_contracts::MachineConnectionAttachment;
use fleet_rpc::{CallFailure, CorrelatedRpc, Envelope, IndependentReplyRpc};
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use std::{future::Future, sync::Arc, time::Duration};
use workspace_ids::RouterRunId;

pub const TYPED_LINK_CALL_TIMEOUT: Duration = Duration::from_secs(5);

pub type MacCallResult<R> = Result<
    TypedCallResult<Envelope<<R as fleet_rpc::Rpc>::Target, <R as fleet_rpc::Rpc>::Reply>>,
    CallFailure,
>;

/// A correlated answer and any run binding authorized for the originating socket.
pub struct DispatchedCentralCall {
    pub result: Box<TypedCallResult<CentralCallReply>>,
    pub registered_run: Option<RouterRunId>,
    pub completion: Option<LinkCallCompletion>,
}

pub enum TypedCentralCallDispatch {
    Reply(DispatchedCentralCall),
    RetiredCarrier,
}

impl DispatchedCentralCall {
    fn refused(reason: LinkCallRefusal) -> Self {
        Self {
            result: Box::new(TypedCallResult::Refused { reason }),
            registered_run: None,
            completion: None,
        }
    }
}

/// Check the receiver before applying the typed route and tag the reply with its marker.
pub async fn dispatch_registered_central_call<R, Handler, Answer>(
    expected_target: &R::Target,
    request: Envelope<R::Target, R::Request>,
    handler: Handler,
) -> TypedCallResult<CentralCallReply>
where
    R: CentralLinkRpc + IndependentReplyRpc,
    Handler: FnOnce(R::Request) -> Answer,
    Answer: Future<Output = R::Reply>,
{
    match fleet_rpc::dispatch::<R, _, _>(expected_target, request, handler).await {
        Ok(envelope) => TypedCallResult::Answered {
            reply: R::reply(envelope),
        },
        Err(fleet_rpc::TargetMismatch) => TypedCallResult::Refused {
            reason: LinkCallRefusal::WrongTarget,
        },
    }
}

/// A call addressed to the authenticated organization, checked before borrowing its store.
pub struct TargetCheckedCentralCall<R: CentralLinkRpc>(Envelope<R::Target, R::Request>);

impl<R: CentralLinkRpc> TargetCheckedCentralCall<R> {
    pub fn into_body(self) -> R::Request {
        self.0.body
    }

    pub fn check(
        expected_target: &R::Target,
        request: Envelope<R::Target, R::Request>,
    ) -> Result<Self, LinkCallRefusal> {
        if &request.target == expected_target {
            Ok(Self(request))
        } else {
            Err(LinkCallRefusal::WrongTarget)
        }
    }
}

/// Apply a checked route whose reply depends only on its target.
pub async fn dispatch_fallible_central_call<R, Handler, Answer, Failure>(
    request: TargetCheckedCentralCall<R>,
    handler: Handler,
) -> Result<CentralCallReply, Failure>
where
    R: CentralLinkRpc + IndependentReplyRpc,
    Handler: FnOnce(R::Request) -> Answer,
    Answer: Future<Output = Result<R::Reply, Failure>>,
{
    dispatch_fallible(request, handler, Ok).await
}

/// Validate a correlated service answer while the caller still owns the transaction.
pub async fn dispatch_fallible_correlated_central_call<R, Handler, Answer, Failure>(
    request: TargetCheckedCentralCall<R>,
    handler: Handler,
) -> Result<CentralCallReply, Failure>
where
    R: CentralLinkRpc + CorrelatedRpc,
    Handler: FnOnce(R::Request) -> Answer,
    Answer: Future<Output = Result<R::Reply, Failure>>,
    Failure: From<R::InvalidReply>,
{
    let context = R::reply_context(&request.0.body);
    dispatch_fallible(request, handler, |reply| {
        R::check_reply(context, reply)
            .map(R::into_wire)
            .map_err(Failure::from)
    })
    .await
}

async fn dispatch_fallible<R, Handler, Answer, Failure>(
    request: TargetCheckedCentralCall<R>,
    handler: Handler,
    verify_reply: impl FnOnce(R::Reply) -> Result<R::Reply, Failure>,
) -> Result<CentralCallReply, Failure>
where
    R: CentralLinkRpc,
    Handler: FnOnce(R::Request) -> Answer,
    Answer: Future<Output = Result<R::Reply, Failure>>,
{
    let Envelope { target, body } = request.0;
    let reply = verify_reply(handler(body).await?)?;
    Ok(R::reply(Envelope {
        target,
        body: reply,
    }))
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub fn with_link_call_dispatcher(mut self, dispatcher: Arc<dyn CentralLinkDispatcher>) -> Self {
        self.link_call_dispatcher = Some(dispatcher);
        self
    }

    pub fn with_approval_delivery_completion(
        mut self,
        schedule: Arc<dyn Fn(LinkCallCompletion) + Send + Sync>,
    ) -> Self {
        #[cfg(feature = "test-support")]
        let schedule = {
            let pauses = self.execution.pause_points().clone();
            Arc::new(move |work| {
                pauses.record_approval_delivery_scheduled();
                schedule(work);
            })
        };
        self.approval_delivery_completion = Some(schedule);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_fixture_link_call_dispatcher(
        mut self,
        dispatcher: Arc<dyn CentralLinkDispatcher>,
    ) -> Self {
        self.fixture_link_calls = true;
        self.with_link_call_dispatcher(dispatcher)
    }

    #[cfg(feature = "test-support")]
    pub async fn fixture_decide_approval(
        &self,
        decision: FixtureApprovalDecision,
    ) -> Result<Option<LinkCallCompletion>, StoreFailure> {
        self.link_call_dispatcher
            .as_ref()
            .ok_or(StoreFailure::Unavailable)?
            .fixture_decide_approval(self.execution.organization().clone(), decision)
            .await
    }

    #[cfg(feature = "test-support")]
    pub fn fixture_link_calls_enabled(&self) -> bool {
        self.fixture_link_calls
    }

    #[cfg(feature = "test-support")]
    pub async fn dispatch_fixture_central_probe(
        &self,
        attachment: &MachineConnectionAttachment,
        request: central_link_protocol::fixture_central_probe::ProbeRequestEnvelope,
    ) -> Result<
        TypedCallResult<central_link_protocol::fixture_central_probe::ProbeReplyEnvelope>,
        StoreFailure,
    > {
        use central_link_protocol::test_calls::ProbeReply;
        if !self.fixture_link_calls {
            return Ok(TypedCallResult::Refused {
                reason: LinkCallRefusal::UnknownCall,
            });
        }
        let result = match self.restore_machine_link_request(attachment).await? {
            MachineLinkRequestAuthority::Admitted(machine)
                if machine.machine_id() == &request.target =>
            {
                TypedCallResult::Answered {
                    reply: Envelope {
                        target: request.target,
                        body: ProbeReply {
                            echoed: request.body.sequence,
                        },
                    },
                }
            }
            MachineLinkRequestAuthority::Admitted(_) => TypedCallResult::Refused {
                reason: LinkCallRefusal::WrongTarget,
            },
            MachineLinkRequestAuthority::Refused(cause) => TypedCallResult::Refused {
                reason: LinkCallRefusal::AuthorityLapsed { cause },
            },
            MachineLinkRequestAuthority::TemporarilyUnavailable => {
                return Err(StoreFailure::Unavailable);
            }
        };
        Ok(result)
    }

    pub fn recover_approval_endings(
        &self,
        connection: crate::ValidatedMachineConnection,
        run: workspace_ids::RouterRunId,
    ) -> Option<LinkCallCompletion> {
        self.link_call_dispatcher
            .as_deref()?
            .recover_approval_endings(connection, run)
    }

    /// Recheck staged ending debt in the physical writer's organization turn.
    pub async fn approval_ending_is_owed_in_held_turn(
        &self,
        holder: &central_link_protocol::approval_rpc::ApprovalHolderTarget,
        request: &workspace_ids::ApprovalRequestId,
    ) -> Result<bool, StoreFailure> {
        self.link_call_dispatcher
            .as_ref()
            .ok_or(StoreFailure::Unavailable)?
            .approval_ending_is_owed(holder, request)
            .await
    }

    /// Called while the physical writer retains the organization turn.
    pub async fn approval_notice_deadline_in_held_turn(
        &self,
        notice: &central_link_protocol::approval_rpc::ApprovalNoticeEnvelope,
    ) -> Result<Option<central_engine_model::EngineTime>, StoreFailure> {
        self.link_call_dispatcher
            .as_ref()
            .ok_or(StoreFailure::Unavailable)?
            .approval_notice_deadline(notice)
            .await
    }

    pub fn recover_approval_notices(
        &self,
        connection: crate::ValidatedMachineConnection,
    ) -> Option<LinkCallCompletion> {
        self.recover_approval_round(connection, None, true)
    }

    pub fn recover_approval_round(
        &self,
        connection: crate::ValidatedMachineConnection,
        run: Option<RouterRunId>,
        notices: bool,
    ) -> Option<LinkCallCompletion> {
        if !notices {
            return self.recover_approval_endings(connection, run?);
        }
        let recovery = self
            .link_call_dispatcher
            .as_deref()?
            .recover_approval_notices(connection, run);
        #[cfg(feature = "test-support")]
        {
            let pauses = self.execution.pause_points().clone();
            Some(Box::pin(async move {
                recovery.await;
                pauses
                    .reached_central(fleet_runtime::PausePoint::AfterApprovalNoticeRecovery)
                    .await;
            }))
        }
        #[cfg(not(feature = "test-support"))]
        Some(recovery)
    }

    /// A missing request is a well-formed but unregistered frame header from the decoder.
    pub async fn dispatch_typed_central_call(
        &self,
        attachment: &MachineConnectionAttachment,
        request: Option<CentralCall>,
        carrier: TypedCallCarrier,
        current_socket: impl FnOnce() -> bool,
    ) -> Result<TypedCentralCallDispatch, StoreFailure> {
        let authority = match &carrier {
            TypedCallCarrier::Session => self.restore_machine_link_request(attachment).await?,
            TypedCallCarrier::Approval { .. } => {
                match self.restore_live_authority_held(attachment).await? {
                    Ok(machine) => MachineLinkRequestAuthority::Admitted(machine),
                    Err(refusal) => MachineLinkRequestAuthority::Refused(refusal.close),
                }
            }
        };
        let machine = match authority {
            MachineLinkRequestAuthority::Admitted(machine) => machine,
            MachineLinkRequestAuthority::Refused(cause) => {
                return Ok(TypedCentralCallDispatch::Reply(
                    DispatchedCentralCall::refused(LinkCallRefusal::AuthorityLapsed { cause }),
                ));
            }
            MachineLinkRequestAuthority::TemporarilyUnavailable => {
                return Err(StoreFailure::Unavailable);
            }
        };
        if let Some(refused) = person_only_refusal(request.as_ref()) {
            return Ok(refused);
        }
        if let Some(
            call @ (CentralCall::RegisterMachineHandoffKey(_)
            | CentralCall::PublishMachineHarnessSnapshot(_)
            | CentralCall::ReportMachineOnboardingChallenge(_)
            | CentralCall::SettleMachineOnboardingCeremony(_)
            | CentralCall::ReportWorkspaceExtensionProjection(_)),
        ) = request
        {
            let _turn = self.execution.take_central_turn_for_admission().await;
            if !current_socket() {
                return Ok(TypedCentralCallDispatch::RetiredCarrier);
            }
            if let Err(refusal) = self.restore_live_authority_held(attachment).await? {
                return Ok(TypedCentralCallDispatch::Reply(
                    DispatchedCentralCall::refused(LinkCallRefusal::AuthorityLapsed {
                        cause: refusal.close,
                    }),
                ));
            }
            let service = crate::harness_accounts::HarnessAccounts::new(self);
            let result = Box::pin(service.handle_harness_machine(&machine, call)).await?;
            return Ok(TypedCentralCallDispatch::Reply(DispatchedCentralCall {
                result: Box::new(result),
                registered_run: None,
                completion: None,
            }));
        }
        if let Some(CentralCall::ReadMachineWorkspaces(envelope)) = request {
            use central_link_protocol::machine_workspaces_rpc::{
                MachineWorkspace, MachineWorkspacesReply, ReadMachineWorkspacesRpc,
                valid_workspace_list,
            };
            if &envelope.target != machine.organization_id() {
                return Ok(TypedCentralCallDispatch::Reply(
                    DispatchedCentralCall::refused(LinkCallRefusal::WrongTarget),
                ));
            }
            let _turn = self.execution.take_central_turn_for_admission().await;
            if !current_socket() {
                return Ok(TypedCentralCallDispatch::RetiredCarrier);
            }
            let body = if self.restore_live_authority_held(attachment).await?.is_err() {
                MachineWorkspacesReply::Revoked {}
            } else {
                let allowed = self
                    .machine_login_service()
                    .active_workspaces(machine.machine_id())
                    .await?;
                if allowed.len()
                    > central_link_protocol::person_link_rpc::MAX_ACTIVE_ALLOWANCES_PER_MACHINE
                    || allowed
                        .iter()
                        .collect::<std::collections::BTreeSet<_>>()
                        .len()
                        != allowed.len()
                {
                    return Err(fleet_runtime_ports::workspace_decode_error::corrupt(
                        "login_machine_allowances.active_set",
                    ));
                }
                let directory = fleet_workspace_directory::CentralWorkspaceDirectory::new(
                    self.execution.statement_host(),
                );
                let workspaces: Vec<_> = directory
                    .active_machine_directory(&allowed)
                    .await?
                    .into_iter()
                    .map(|(workspace_id, name)| MachineWorkspace { workspace_id, name })
                    .collect();
                if !valid_workspace_list(&workspaces) {
                    return Err(fleet_runtime_ports::workspace_decode_error::corrupt(
                        "directory_workspaces.order",
                    ));
                }
                MachineWorkspacesReply::Answered { workspaces }
            };
            let reply = ReadMachineWorkspacesRpc::reply(Envelope {
                target: envelope.target,
                body,
            });
            return Ok(TypedCentralCallDispatch::Reply(DispatchedCentralCall {
                result: Box::new(TypedCallResult::Answered { reply }),
                registered_run: None,
                completion: None,
            }));
        }
        // Session approvals are Central governance rows: answered here under
        // the organization turn, never by the session transaction dispatcher.
        if let Some(CentralCall::SessionActionApproval(envelope)) = request {
            // Boxed so this rarely taken arm does not grow every link call's future.
            return Box::pin(self.dispatch_session_action_approval(&machine, envelope)).await;
        }
        let (Some(dispatcher), Some(request)) = (self.link_call_dispatcher.as_deref(), request)
        else {
            return Ok(TypedCentralCallDispatch::Reply(
                DispatchedCentralCall::refused(LinkCallRefusal::UnknownCall),
            ));
        };
        let requested_run = match &request {
            CentralCall::RegisterRun(envelope)
                if &envelope.target.organization_id == machine.organization_id() =>
            {
                Some(envelope.body.router_run.clone())
            }
            _ => None,
        };
        #[cfg(feature = "test-support")]
        if matches!(
            &request,
            CentralCall::CheckSessionStartEligibility(_)
                | CentralCall::RegisterFleetSession(_)
                | CentralCall::CloseSession(_)
                | CentralCall::ReopenSession(_)
                | CentralCall::ListClosedMachineSessions(_)
                | CentralCall::EndFleetSession(_)
                | CentralCall::EndedSessionsSince(_)
                | CentralCall::ReattachSession(_)
                | CentralCall::UpdateSessionTitle(_)
        ) {
            self.execution
                .pause_points()
                .reached_central(fleet_runtime::PausePoint::BeforeSessionTransaction)
                .await;
        }
        #[cfg(feature = "test-support")]
        if matches!(
            &request,
            CentralCall::ListApprovalsForSession(_)
                | CentralCall::ReadApprovalForSession(_)
                | CentralCall::DecideApprovalAsSession(_)
                | CentralCall::PassOnApproval(_)
        ) {
            self.execution
                .pause_points()
                .reached_central(fleet_runtime::PausePoint::BeforeParentApprovalTransaction)
                .await;
        }
        #[cfg(feature = "test-support")]
        let is_parent_approval = matches!(
            &request,
            CentralCall::ListApprovalsForSession(_)
                | CentralCall::ReadApprovalForSession(_)
                | CentralCall::DecideApprovalAsSession(_)
                | CentralCall::PassOnApproval(_)
        );
        #[cfg(feature = "test-support")]
        let is_session_reattach = matches!(&request, CentralCall::ReattachSession(_));
        let session_mutation = matches!(
            &request,
            CentralCall::CheckSessionStartEligibility(_)
                | CentralCall::RegisterFleetSession(_)
                | CentralCall::CloseSession(_)
                | CentralCall::ReopenSession(_)
                | CentralCall::EndFleetSession(_)
                | CentralCall::ReattachSession(_)
                | CentralCall::UpdateSessionTitle(_)
        );
        // A session mutation checks its socket and commits in one turn, so a
        // same-enrollment replacement socket registers either before the check
        // or after the commit. Parent approvals are serialized by their
        // approval transaction alone.
        let apply_turn = if session_mutation {
            Some(self.execution.take_central_turn_for_admission().await)
        } else {
            None
        };
        if session_mutation && !current_socket() {
            drop(apply_turn);
            #[cfg(feature = "test-support")]
            self.execution
                .pause_points()
                .reached_central(fleet_runtime::PausePoint::AfterCentralCallDispatch)
                .await;
            return Ok(TypedCentralCallDispatch::RetiredCarrier);
        }
        let CentralCallWork {
            result,
            committed_delivery,
            completion,
            mail_backlog_ready,
        } = dispatcher.dispatch(&machine, request, carrier).await?;
        drop(apply_turn);
        #[cfg(feature = "test-support")]
        self.execution
            .pause_points()
            .reached_central(fleet_runtime::PausePoint::AfterCentralCallDispatch)
            .await;
        if let Some(backlog) = mail_backlog_ready {
            if let Some(previous_machine_id) = backlog.previous_machine_id.clone() {
                (self.mail_claim_retired)(fleet_contracts::MailClaimRetired {
                    machine_id: previous_machine_id,
                });
            }
            (self.mail_backlog_ready)(backlog);
        }
        if let Some(delivery) = committed_delivery
            && let Some(schedule) = &self.approval_delivery_completion
        {
            schedule(delivery);
        }
        #[cfg(feature = "test-support")]
        if is_parent_approval {
            self.execution
                .pause_points()
                .reached_central(fleet_runtime::PausePoint::BeforeParentApprovalReply)
                .await;
        }
        #[cfg(feature = "test-support")]
        if is_session_reattach
            && matches!(
                &result,
                Ok(TypedCallResult::Answered {
                    reply: CentralCallReply::ReattachSession(envelope),
                }) if matches!(
                    envelope.body,
                    fleet_identity_protocol::ReattachSessionReply::Reattached { .. }
                )
            )
        {
            self.execution
                .pause_points()
                .reached_central(fleet_runtime::PausePoint::BeforeSessionReattachReply)
                .await;
        }
        let result = result?;
        let registered_run = requested_run.filter(|_| {
            matches!(
                &result,
                TypedCallResult::Answered {
                    reply: CentralCallReply::RegisterRun(envelope),
                } if &envelope.target.organization_id == machine.organization_id()
                    && matches!(envelope.body, RegisterRunReply::Registered {})
            )
        });
        #[cfg(feature = "test-support")]
        if registered_run.is_some() && completion.is_some() {
            self.execution
                .pause_points()
                .reached_central(fleet_runtime::PausePoint::MacEndingRegistrationRecoveryScheduled)
                .await;
        }
        Ok(TypedCentralCallDispatch::Reply(DispatchedCentralCall {
            result: Box::new(result),
            registered_run,
            completion,
        }))
    }
}

/// Preserve link refusals separately from the service answer and transport failure.
pub fn finish_mac_call<R: MacLinkRpc>(
    expected_target: &R::Target,
    result: TypedCallResult<MacCallReply>,
) -> MacCallResult<R> {
    match result {
        TypedCallResult::Answered { reply } => R::take_reply(reply)
            .filter(|envelope| &envelope.target == expected_target)
            .map(|reply| TypedCallResult::Answered { reply })
            .ok_or(CallFailure::AnswerLost),
        TypedCallResult::Refused { reason } => Ok(TypedCallResult::Refused { reason }),
    }
}

fn person_only_refusal(request: Option<&CentralCall>) -> Option<TypedCentralCallDispatch> {
    if matches!(
        request,
        Some(
            CentralCall::OrganizationTicketSigningKeys(_)
                | CentralCall::ListMachineHarnessSnapshots(_)
                | CentralCall::SetMachineProfilePolicy(_)
                | CentralCall::MachineOnboarding(_)
                | CentralCall::ReadWorkspaceHarnessUsage(_)
                | CentralCall::WorkspaceExtensions(_)
                | CentralCall::WorkspaceCollaboration(_)
                | CentralCall::WorkspaceBot(_)
                | CentralCall::WorkspaceMembership(_)
                | CentralCall::WorkspaceJoinRequest(_)
                | CentralCall::UpdateOrgWorkspaceSettings(_)
                | CentralCall::PersonSessionApproval(_)
                | CentralCall::RecordOwnerDecision(_)
                | CentralCall::AuthorizeSessionReattachment(_)
                | CentralCall::ListWorkspaceThreads(_)
                | CentralCall::ListThreadPosts(_)
                | CentralCall::PostToThread(_)
                | CentralCall::FetchPersonInbox(_)
                | CentralCall::SendPersonDirectNudge(_)
        )
    ) {
        return Some(TypedCentralCallDispatch::Reply(
            DispatchedCentralCall::refused(LinkCallRefusal::NotPermitted),
        ));
    }
    None
}
#[cfg(test)]
#[path = "typed_link_dispatch_test.rs"]
mod tests;
