pub use crate::session_applying_adapters::SessionEntropyUnavailable;
use crate::{
    OrganizationApprovalTransactions, OrganizationSessionTransactions, SessionApplyFailure,
    SessionApplyFault,
    apply_failure::SessionApplySuccess,
    approval_delivery::ApprovalDelivery,
    approval_dispatch::{ApprovalLinkApplication, HolderCommand, HolderReply},
    parent_session_dispatch::{
        ParentApprovalCall, ParentApprovalOperation, dispatch_parent_approval,
    },
    schedule_dispatch::{ScheduleLinkCall, dispatch_schedule_call},
    session_applying_adapters::{ApplyingIds, FillSessionSecret},
    session_reattach_dispatch::{authorize_session_reattachment, reattach_session},
    wake_dispatch::{WakeLinkCall, check_wake_target, dispatch_wake_call},
};
use central_engine_model::EngineTime;
use central_link_protocol::{
    CentralCall, CentralLinkRpc, LinkCallRefusal, TypedCallResult,
    approval_rpc::{RaiseApprovalRpc, RegisterRunRpc, StopApprovalRpc},
    message_wait_rpc::{MessageStatusDetailRpc, ReportMessageWaitsRpc},
    schedule_rpc::{ReportScheduleRunOutcomeRpc, ScheduleCommandRpc},
    session_lifecycle_rpc::{
        CloseSessionRpc, ENDED_SESSIONS_PAGE_BYTES, EndedSessionsSinceRpc,
        ListClosedMachineSessionsRpc, ReopenSessionRpc, UpdateSessionTitleRpc,
    },
    wake_rpc::{WaitWakeFirstFireRpc, WakeCommandRpc},
};
use central_storage::StoreFailure;
use collaboration_central_core::{
    CentralCallWork, CentralLinkDispatcher, NoRemoteCreateMacTransport, RemoteCreateMacTransport,
    TypedCallCarrier, ValidatedMachineConnection, dispatch_fallible_central_call,
};
use fleet_actor_identity::{
    PendingRemoteCreateGrants, SessionCallOutcome, SessionService, SessionServiceError,
};
use fleet_contracts::{CentralObservation, StoredList};
use fleet_identity_protocol::OrganizationId;
use fleet_lent_transaction::CentralTransaction;
use fleet_rpc::Envelope;
use fleet_runtime_ports::{Clock, IdSource, Observer};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use std::{future::Future, pin::Pin, sync::Arc};

#[path = "keep_warm_dispatch.rs"]
mod keep_warm_dispatch;

#[path = "message_dispatch.rs"]
mod message_dispatch;
use message_dispatch::{MessageLinkCall, dispatch_message_call};

#[path = "organization_session_apply.rs"]
mod organization_session_apply;

#[path = "person_approval_dispatch.rs"]
mod person_approval_dispatch;

#[path = "session_create_dispatch.rs"]
mod session_create_dispatch;

#[path = "session_request_dispatch.rs"]
mod session_request_dispatch;

#[derive(Clone)]
struct ApplyingInputs {
    clock: Arc<dyn Clock>,
    ids: Arc<dyn IdSource>,
    fill_secret: FillSessionSecret,
    observer: Arc<dyn Observer<CentralObservation>>,
}

/// The shared dispatch table installed by Central's organization hosts.
pub struct OrganizationLinkDispatcher<Transactions, Approvals> {
    transactions: Transactions,
    inputs: ApplyingInputs,
    approvals: ApprovalLinkApplication<Approvals>,
    ending_transport: Arc<dyn crate::ApprovalDeliveryTransport>,
    pending_create_grants: Arc<PendingRemoteCreateGrants>,
    remote_create_transport: Arc<dyn RemoteCreateMacTransport>,
}

impl<Transactions: OrganizationSessionTransactions, Approvals>
    OrganizationLinkDispatcher<Transactions, Approvals>
{
    pub fn new(
        transactions: Transactions,
        approval_transactions: Approvals,
        ending_transport: Arc<dyn crate::ApprovalDeliveryTransport>,
        clock: Arc<dyn Clock>,
        ids: Arc<dyn IdSource>,
        fill_secret: FillSessionSecret,
        observer: Arc<dyn Observer<CentralObservation>>,
    ) -> Self {
        Self {
            transactions,
            ending_transport,
            pending_create_grants: Arc::new(PendingRemoteCreateGrants::new()),
            remote_create_transport: Arc::new(NoRemoteCreateMacTransport),
            approvals: ApprovalLinkApplication {
                transactions: Arc::new(approval_transactions),
                clock: clock.clone(),
                ids: ids.clone(),
            },
            inputs: ApplyingInputs {
                clock,
                ids,
                fill_secret,
                observer,
            },
        }
    }

    #[must_use]
    pub fn with_remote_create_transport(
        mut self,
        transport: Arc<dyn RemoteCreateMacTransport>,
    ) -> Self {
        self.remote_create_transport = transport;
        self
    }

    fn approval_delivery(&self) -> ApprovalDelivery<Approvals> {
        ApprovalDelivery {
            application: self.approvals.clone(),
            transport: self.ending_transport.clone(),
        }
    }
}

impl<Transactions, Approvals, Db> CentralLinkDispatcher
    for OrganizationLinkDispatcher<Transactions, Approvals>
where
    Transactions: OrganizationSessionTransactions,
    Approvals: OrganizationApprovalTransactions,
    for<'loan> Approvals::Transaction<'loan>: CentralTransaction<Database = Db>,
    for<'loan> Transactions::Transaction<'loan>: CentralTransaction<Database = Db>,
    Db: Database,
    Db::Arguments: IntoArguments<Db>,
    String: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<String>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<i64>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    i64: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    for<'row> &'row str: ColumnIndex<Db::Row>,
{
    fn plan_verified_person_actor<'call>(
        &'call self,
        organization: &'call OrganizationId,
        person: &'call workspace_ids::PersonId,
        now: EngineTime,
    ) -> collaboration_central_core::PersonActorPlanFuture<'call> {
        self.plan_person_actor(organization, person, now)
    }

    fn session_recipient_standings_by_ids<'call>(
        &'call self,
        organization: &'call fleet_identity_protocol::OrganizationId,
        ids: &'call [workspace_ids::CentralSessionId],
    ) -> collaboration_central_core::SessionStandingsFuture<'call> {
        self.read_recipient_standings_by_ids(organization, ids)
    }

    fn session_recipient_standing<'call>(
        &'call self,
        organization: &'call OrganizationId,
        address: &'call workspace_ids::SessionRef,
    ) -> Pin<
        Box<
            dyn Future<
                    Output = Result<
                        fleet_identity_protocol::SessionRecipientStanding,
                        StoreFailure,
                    >,
                > + Send
                + 'call,
        >,
    > {
        self.read_recipient_standing(organization, address)
    }

    fn authenticate_workspace_session<'call>(
        &'call self,
        machine: &'call ValidatedMachineConnection,
        claimed: &'call workspace_ids::SessionRef,
        proof: &'call central_link_protocol::SessionRequestProof,
    ) -> collaboration_central_core::SessionAdmissionFuture<'call> {
        self.check_workspace_session(machine, claimed, proof)
    }

    #[cfg(feature = "test-support")]
    fn fixture_decide_approval(
        &self,
        organization: OrganizationId,
        decision: collaboration_central_core::FixtureApprovalDecision,
    ) -> Pin<
        Box<
            dyn Future<
                    Output = Result<
                        Option<collaboration_central_core::LinkCallCompletion>,
                        StoreFailure,
                    >,
                > + Send
                + '_,
        >,
    > {
        self.approval_delivery()
            .fixture_decide(organization, decision)
    }

    fn recover_approval_endings(
        &self,
        machine: ValidatedMachineConnection,
        run: workspace_ids::RouterRunId,
    ) -> Option<collaboration_central_core::LinkCallCompletion> {
        self.approval_delivery().after_reply(
            fleet_approvals::CommittedApprovalEffects::default(),
            Some((machine, run)),
        )
    }

    fn end_approval_enrollment(
        &self,
        organization: OrganizationId,
        invalidation: fleet_contracts::EnrollmentInvalidation,
        statements: Vec<central_storage::GuardedStatement>,
    ) -> Pin<
        Box<
            dyn Future<
                    Output = Result<
                        collaboration_central_core::CommittedEnrollmentEnd,
                        StoreFailure,
                    >,
                > + Send
                + '_,
        >,
    > {
        let delivery = self.approval_delivery();
        Box::pin(async move {
            let ended = self
                .approvals
                .end_enrollment(organization, invalidation, statements)
                .await?;
            Ok(collaboration_central_core::CommittedEnrollmentEnd {
                completion: delivery.after_reply(
                    fleet_approvals::CommittedApprovalEffects {
                        settled_mac_calls: ended.settled_mac_calls,
                        ..Default::default()
                    },
                    None,
                ),
                publication_failure: ended.publication_failure,
            })
        })
    }

    fn approval_ending_is_owed<'call>(
        &'call self,
        holder: &'call central_link_protocol::approval_rpc::ApprovalHolderTarget,
        request: &'call workspace_ids::ApprovalRequestId,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreFailure>> + Send + 'call>> {
        let delivery = self.approval_delivery();
        Box::pin(async move { delivery.ending_is_owed(holder, request).await })
    }

    fn approval_notice_deadline<'call>(
        &'call self,
        notice: &'call central_link_protocol::approval_rpc::ApprovalNoticeEnvelope,
    ) -> Pin<Box<dyn Future<Output = Result<Option<EngineTime>, StoreFailure>> + Send + 'call>>
    {
        let delivery = self.approval_delivery();
        Box::pin(async move { delivery.notice_deadline(notice).await })
    }

    fn recover_approval_notices(
        &self,
        machine: ValidatedMachineConnection,
        run: Option<workspace_ids::RouterRunId>,
    ) -> collaboration_central_core::LinkCallCompletion {
        self.approval_delivery().recover_round(machine, run, true)
    }

    fn apply_approval_deadline(
        &self,
        organization: OrganizationId,
        deadline: central_engine_model::DueRow,
        pass: &fleet_engine::RunningPass,
    ) -> Pin<
        Box<
            dyn Future<
                    Output = Result<
                        collaboration_central_core::AppliedApprovalDeadline,
                        fleet_engine::CheckedDueFailure,
                    >,
                > + Send
                + '_,
        >,
    > {
        self.approval_delivery()
            .apply_deadline(organization, deadline, pass)
    }

    fn authorize_session_reattachment<'call>(
        &'call self,
        owner: collaboration_central_core::OwnerReattachAuthority,
        request: fleet_identity_protocol::AuthorizeSessionReattachment,
        floor_guards: Vec<central_storage::GuardedStatement>,
    ) -> Pin<
        Box<
            dyn Future<
                    Output = Result<
                        fleet_identity_protocol::AuthorizeSessionReattachmentReply,
                        StoreFailure,
                    >,
                > + Send
                + 'call,
        >,
    > {
        Box::pin(async move {
            authorize_session_reattachment(&self.approvals, owner, request, floor_guards).await
        })
    }

    fn dispatch<'call>(
        &'call self,
        machine: &'call ValidatedMachineConnection,
        request: CentralCall,
        carrier: TypedCallCarrier,
    ) -> Pin<Box<dyn Future<Output = Result<CentralCallWork, StoreFailure>> + Send + 'call>> {
        Box::pin(async move {
            match request {
                CentralCall::WorkspaceCollaboration(_)
                | CentralCall::WorkspaceBot(_)
                | CentralCall::WorkspaceMembership(_)
                | CentralCall::WorkspaceJoinRequest(_)
                | CentralCall::UpdateOrgWorkspaceSettings(_)
                | CentralCall::PersonSessionApproval(_)
                // Board and nudge calls belong to a signed-in person only.
                | CentralCall::ListWorkspaceThreads(_)
                | CentralCall::ListThreadPosts(_)
                | CentralCall::PostToThread(_)
                | CentralCall::FetchPersonInbox(_)
                | CentralCall::SendPersonDirectNudge(_)
                | CentralCall::OrganizationTicketSigningKeys(_)
                // MCP management and tool-approval decisions belong to a
                // signed-in person; no session decides or passes one on (D7).
                | CentralCall::McpPerson(_)
                // Answered by the runtime's governance store before dispatch.
                | CentralCall::SessionActionApproval(_)
                | CentralCall::RecordOwnerDecision(_) => Ok(TypedCallResult::Refused {
                    reason: LinkCallRefusal::NotPermitted,
                }
                .into()),
                CentralCall::ListOrganizationWorkspaces(_)
                | CentralCall::CreateOrganizationWorkspace(_)
                | CentralCall::LookupOrganizationWorkspace(_)
                | CentralCall::ReadOrganizationChangeRecords(_)
                | CentralCall::RevokeOrganizationMachineEnrollment(_)
                | CentralCall::EngineRepair(_)
                | CentralCall::ListOrganizationMachines(_)
                | CentralCall::SetMachineWorkspaceAllowance(_)
                | CentralCall::ListPersonApprovals(_)
                | CentralCall::ReadPersonApproval(_)
                | CentralCall::DecidePersonApproval(_)
                | CentralCall::ListPersonSessions(_)
                | CentralCall::IssueMachineCapabilityTicket(_)
                | CentralCall::AuthorizeSessionReattachment(_) => Ok(TypedCallResult::Refused {
                    reason: LinkCallRefusal::WrongTarget,
                }
                .into()),
                CentralCall::ListMachineHarnessSnapshots(_)
                | CentralCall::SetMachineProfilePolicy(_)
                | CentralCall::MachineOnboarding(_)
                | CentralCall::ReadWorkspaceHarnessUsage(_)
                | CentralCall::WorkspaceExtensions(_)
                | CentralCall::RegisterMachineHandoffKey(_)
                | CentralCall::PublishMachineHarnessSnapshot(_)
                | CentralCall::ReportMachineOnboardingChallenge(_)
                | CentralCall::SettleMachineOnboardingCeremony(_)
                | CentralCall::ReportWorkspaceExtensionProjection(_) => Ok(TypedCallResult::Refused {
                    reason: LinkCallRefusal::UnknownCall,
                }
                .into()),
                CentralCall::ReadMachineWorkspaces(_) => Ok(TypedCallResult::Refused {reason:LinkCallRefusal::WrongTarget}.into()),
                CentralCall::CheckSessionStartEligibility(request) => {
                    use central_link_protocol::session_lifecycle_rpc::CheckSessionStartEligibilityRpc;
                    let grants = Arc::clone(&self.pending_create_grants);
                    self.apply::<CheckSessionStartEligibilityRpc>(machine,request, move |request,loan,machine,_inputs,time| {
                        Box::pin(async move {
                            collaboration_central_core::dispatch_fallible_correlated_central_call(request, |body| async move {
                                SessionService::in_transaction(loan).check_session_start_eligibility(&machine,&body,time,grants.as_ref()).await.map_err(SessionApplyFailure::Store)
                            }).await.map(|reply|SessionApplySuccess::Answered(Box::new(reply)))
                        })
                    }).await.map(CentralCallWork::from)
                }
                CentralCall::RegisterFleetSession(request) => {
                    self.dispatch_registration(machine, request).await
                }
                CentralCall::CreateSession(request) => {
                    self.dispatch_machine_create_session(machine, request).await
                }
                CentralCall::CloseSession(request) => self
                    .apply::<CloseSessionRpc>(
                        machine,
                        request,
                        |request, loan, machine, inputs, time| {
                            Box::pin(async move {
                                collaboration_central_core::dispatch_fallible_correlated_central_call(request, |body| async {
                                    let mut service = SessionService::in_transaction(loan);
                                    let mut ids = ApplyingIds(inputs.ids.as_ref());
                                    let mut context = central_engine_model::Context { now: time, ids: &mut ids };
                                    let result = service
                                        .close_session(&machine, body, &mut context)
                                        .await;
                                    session_reply(result)
                                })
                                .await
                                .map(|reply| SessionApplySuccess::Answered(Box::new(reply)))
                            })
                        },
                    )
                    .await
                    .map(CentralCallWork::from),
                CentralCall::ReopenSession(request) => self
                    .apply::<ReopenSessionRpc>(
                        machine,
                        request,
                        |request, loan, machine, inputs, time| {
                            Box::pin(async move {
                                collaboration_central_core::dispatch_fallible_correlated_central_call(request, |body| async {
                                    let mut service = SessionService::in_transaction(loan);
                                    let mut ids = ApplyingIds(inputs.ids.as_ref());
                                    let mut context = central_engine_model::Context { now: time, ids: &mut ids };
                                    let result = service
                                        .reopen_session(&machine, body, &mut context)
                                        .await;
                                    session_reply(result)
                                })
                                .await
                                .map(|reply| SessionApplySuccess::Answered(Box::new(reply)))
                            })
                        },
                    )
                    .await
                    .map(CentralCallWork::from),
                CentralCall::ListClosedMachineSessions(request) => self
                    .apply::<ListClosedMachineSessionsRpc>(
                        machine,
                        request,
                        |request, loan, machine, _inputs, _time| {
                            Box::pin(async move {
                                dispatch_fallible_central_call(request, |body| async {
                                    let mut service = SessionService::in_transaction(loan);
                                    let result = service
                                        .list_closed_machine_sessions(&machine, body, ENDED_SESSIONS_PAGE_BYTES)
                                        .await;
                                    session_reply(result)
                                })
                                .await
                                .map(|reply| SessionApplySuccess::Answered(Box::new(reply)))
                            })
                        },
                    )
                    .await
                    .map(CentralCallWork::from),
                CentralCall::EndedSessionsSince(request) => self
                    .apply::<EndedSessionsSinceRpc>(
                        machine,
                        request,
                        |request, loan, machine, inputs, _time| {
                            Box::pin(async move {
                                dispatch_fallible_central_call(request, |body| async {
                                    let mut service = SessionService::in_transaction(loan);
                                    let result = service
                                        .ended_sessions_since(&machine, body, ENDED_SESSIONS_PAGE_BYTES)
                                        .await;
                                    let (page, skipped) = session_reply(result)?;
                                    if skipped.count() > 0 {
                                        inputs.observer.observe(CentralObservation::UnreadableStoredRows {
                                            list: StoredList::EndedSessionsSince,
                                            skipped,
                                        });
                                    }
                                    Ok(page)
                                })
                                .await
                                .map(|reply| SessionApplySuccess::Answered(Box::new(reply)))
                            })
                        },
                    )
                    .await
                    .map(CentralCallWork::from),
                CentralCall::UpdateSessionTitle(request) => self
                    .apply::<UpdateSessionTitleRpc>(
                        machine,
                        request,
                        |request, loan, machine, _inputs, time| {
                            Box::pin(async move {
                                dispatch_fallible_central_call(request, |body| async {
                                    let mut service = SessionService::in_transaction(loan);
                                    session_reply(service.update_title(&machine, body, time).await)
                                })
                                .await
                                .map(|reply| SessionApplySuccess::Answered(Box::new(reply)))
                            })
                        },
                    )
                    .await
                    .map(CentralCallWork::from),
                CentralCall::EndFleetSession(request) => {
                    self.approval_delivery().end_session(machine, request).await
                }
                CentralCall::ReattachSession(request) => {
                    reattach_session(
                        &self.approval_delivery(),
                        machine,
                        request,
                        self.inputs.fill_secret,
                    )
                    .await
                }
                CentralCall::ScheduleCommand(request) => {
                    let call = check_wake_target::<ScheduleCommandRpc>(machine, request);
                    dispatch_schedule_call(
                        &self.approvals,
                        machine,
                        call.map(ScheduleLinkCall::Command),
                    )
                    .await
                }
                CentralCall::ReportScheduleRunOutcome(request) => {
                    let call = check_wake_target::<ReportScheduleRunOutcomeRpc>(machine, request);
                    dispatch_schedule_call(
                        &self.approvals,
                        machine,
                        call.map(ScheduleLinkCall::Report),
                    )
                    .await
                }
                CentralCall::ReportMessageWaits(request) => {
                    let call = check_wake_target::<ReportMessageWaitsRpc>(machine, request);
                    dispatch_message_call(&self.approvals, machine, call.map(MessageLinkCall::Report))
                        .await
                }
                CentralCall::MessageStatusDetail(request) => {
                    let call = check_wake_target::<MessageStatusDetailRpc>(machine, request);
                    dispatch_message_call(&self.approvals, machine, call.map(MessageLinkCall::Detail))
                        .await
                }
                CentralCall::WakeCommand(request) => {
                    let call = check_wake_target::<WakeCommandRpc>(machine, request);
                    dispatch_wake_call(&self.approvals, machine, call.map(WakeLinkCall::Command))
                        .await
                }
                CentralCall::WaitWakeFirstFire(request) => {
                    let call = check_wake_target::<WaitWakeFirstFireRpc>(machine, request);
                    dispatch_wake_call(&self.approvals, machine, call.map(WakeLinkCall::Wait)).await
                }
                CentralCall::KeepWarmCommand(request) => {
                    self.dispatch_keep_warm_command(machine, request).await
                }
                CentralCall::ListApprovalsForSession(request) => {
                    dispatch_parent_approval(
                        &self.approval_delivery(),
                        machine,
                        ParentApprovalCall::new(request, ParentApprovalOperation::List),
                    )
                    .await
                }
                CentralCall::ReadApprovalForSession(request) => {
                    dispatch_parent_approval(
                        &self.approval_delivery(),
                        machine,
                        ParentApprovalCall::new(request, ParentApprovalOperation::Read),
                    )
                    .await
                }
                CentralCall::DecideApprovalAsSession(request) => {
                    dispatch_parent_approval(
                        &self.approval_delivery(),
                        machine,
                        ParentApprovalCall::new(request, ParentApprovalOperation::Decide),
                    )
                    .await
                }
                CentralCall::PassOnApproval(request) => {
                    dispatch_parent_approval(
                        &self.approval_delivery(),
                        machine,
                        ParentApprovalCall::new(request, ParentApprovalOperation::PassOn),
                    )
                    .await
                }
                CentralCall::RegisterRun(request) => {
                    let run = request.body.router_run.clone();
                    self.approval_delivery()
                        .dispatch_holder::<RegisterRunRpc>(
                            machine,
                            request,
                            (run, &carrier),
                            |_| HolderCommand::Register,
                            |target, reply| {
                                if let HolderReply::Register(body) = reply {
                                    Some(RegisterRunRpc::reply(Envelope { target, body }))
                                } else {
                                    None
                                }
                            },
                        )
                        .await
                }
                CentralCall::Raise(request) => {
                    let run = request.body.router_run().clone();
                    self.approval_delivery()
                        .dispatch_holder::<RaiseApprovalRpc>(
                            machine,
                            request,
                            (run, &carrier),
                            |body| HolderCommand::Raise(Box::new(body)),
                            |target, reply| {
                                if let HolderReply::Raise(body) = reply {
                                    Some(RaiseApprovalRpc::reply(Envelope { target, body }))
                                } else {
                                    None
                                }
                            },
                        )
                        .await
                }
                CentralCall::Stop(request) => {
                    use approval_request_protocol::StopRequest;
                    let StopRequest::Provider { router_run, .. } = &request.body;
                    let run = router_run.clone();
                    self.approval_delivery()
                        .dispatch_holder::<StopApprovalRpc>(
                            machine,
                            request,
                            (run, &carrier),
                            HolderCommand::Stop,
                            |target, reply| {
                                if let HolderReply::Stop(body) = reply {
                                    Some(StopApprovalRpc::reply(Envelope { target, body }))
                                } else {
                                    None
                                }
                            },
                        )
                        .await
                }
            }
        })
    }

    fn dispatch_person_create_session<'call>(
        &'call self,
        organization: &'call OrganizationId,
        caller: collaboration_central_core::OwnerCreateAuthority,
        request: central_link_protocol::session_create_rpc::CreateRemoteSessionRequest,
    ) -> Pin<
        Box<
            dyn Future<
                    Output = Result<
                        collaboration_central_core::PersonCreateSessionOutcome,
                        StoreFailure,
                    >,
                > + Send
                + 'call,
        >,
    > {
        self.dispatch_owner_create_session(
            organization,
            fleet_actor_identity::OwnerCreateCaller {
                person_id: caller.person_id,
                organization_revision: caller.organization_revision,
                person_revision: caller.person_revision,
                valid_until_ms: caller.valid_until_ms,
            },
            request,
        )
    }
}

fn session_reply<Reply>(
    outcome: Result<SessionCallOutcome<Reply>, SessionServiceError>,
) -> Result<Reply, SessionApplyFailure> {
    match outcome? {
        SessionCallOutcome::Answered(reply) => Ok(reply),
        SessionCallOutcome::Revoked => Err(SessionApplyFailure::Terminal(
            SessionApplyFault::InconsistentEnrollment,
        )),
    }
}
