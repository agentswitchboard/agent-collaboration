//! Prompt admission and outcome reporting share the organization loan.
use super::{
    ApplyingIds, CentralCallWork, CentralTransaction, ColumnIndex, CreateSessionTarget, Database,
    Decode, DeliverRemotePromptOutcome, Encode, Envelope, ExecutePromptSessionReply, IntoArguments,
    MacCall, OrganizationId, OrganizationLinkDispatcher, OrganizationSessionTransactions,
    PendingCall, PresentedSessionSecret, PromptRemoteSession, PromptRemoteSessionRefusal,
    PromptRemoteSessionRpc, PromptSession, ReadPromptPart, ReadPromptPartReply,
    ReadRemotePromptPart, ReadRemotePromptPartRpc, RegisteredSessionRecord,
    ReportRemotePromptOutcome, ReportRemotePromptOutcomeReply, ReportRemotePromptOutcomeRpc,
    SessionApplyFailure, SessionApplySuccess, SessionRef, SessionService, StagePromptPart,
    StagePromptPartReply, StageRemotePromptPart, StageRemotePromptPartRpc, Standing, StoreFailure,
    Type, ValidatedMachineConnection, dispatch_fallible_central_call, schedule, standing,
};
impl<Transactions, Approvals, Db> OrganizationLinkDispatcher<Transactions, Approvals>
where
    Transactions: OrganizationSessionTransactions,
    Approvals: Send + Sync,
    for<'loan> Transactions::Transaction<'loan>: CentralTransaction<Database = Db>,
    Db: Database,
    Db::Arguments: IntoArguments<Db>,
    String: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<String>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<i64>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    i64: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    for<'row> &'row str: ColumnIndex<Db::Row>,
{
    pub(in super::super) async fn dispatch_stage_remote_prompt_part(
        &self,
        machine: &ValidatedMachineConnection,
        request: Envelope<OrganizationId, StageRemotePromptPart>,
    ) -> Result<CentralCallWork, StoreFailure> {
        let slot = PendingCall::default();
        let pending = slot.clone();
        let result = self
            .apply::<StageRemotePromptPartRpc>(
                machine,
                request,
                move |request, loan, machine, inputs, time| {
                    Box::pin(async move {
                        dispatch_fallible_central_call(request, |body| async move {
                            let mut ids = ApplyingIds(inputs.ids.as_ref());
                            let mut context = central_engine_model::Context {
                                now: time,
                                ids: &mut ids,
                            };
                            let address = SessionRef {
                                machine_id: body.target_machine_id,
                                session_id: body.target_session_id.clone(),
                            };
                            let caller_central_session_id =
                                body.caller_session.central_session_id.clone();
                            let (row, label) = match authorize_prompt_target(
                                loan,
                                &machine,
                                body.caller_session,
                                &address,
                                &mut context,
                            )
                            .await?
                            {
                                Ok(pair) => pair,
                                Err(reason) => return Ok(StagePromptPartReply::Refused { reason }),
                            };
                            match row.state {
                                Standing::Closed { .. } => {
                                    return Ok(StagePromptPartReply::Refused {
                                        reason: PromptRemoteSessionRefusal::SessionClosed {},
                                    });
                                }
                                Standing::Ended { .. } | Standing::Detached { .. } => {
                                    return Ok(StagePromptPartReply::Refused {
                                        reason: PromptRemoteSessionRefusal::SessionEnded {},
                                    });
                                }
                                Standing::Active {} => {}
                            }
                            let target = CreateSessionTarget {
                                organization_id: machine.organization_id().clone(),
                                machine_id: address.machine_id,
                                enrollment_id: row.enrollment_id,
                            };
                            let request = StagePromptPart {
                                caller_central_session_id,
                                operation_id: body.operation_id,
                                offset: body.offset,
                                chunk: body.chunk,
                                total_bytes: body.total_bytes,
                                sha512: body.sha512,
                            };
                            schedule(
                                &pending,
                                MacCall::StagePromptPart(Envelope {
                                    target,
                                    body: request,
                                }),
                                label,
                            );
                            Ok(StagePromptPartReply::Refused {
                                reason: PromptRemoteSessionRefusal::Unavailable {},
                            })
                        })
                        .await
                        .map(|reply| SessionApplySuccess::Answered(Box::new(reply)))
                    })
                },
            )
            .await?;
        self.forward_after_commit(result, slot).await
    }

    pub(in super::super) async fn dispatch_prompt_remote_session(
        &self,
        machine: &ValidatedMachineConnection,
        request: Envelope<OrganizationId, PromptRemoteSession>,
    ) -> Result<CentralCallWork, StoreFailure> {
        let slot = PendingCall::default();
        let pending = slot.clone();
        let result = self
            .apply::<PromptRemoteSessionRpc>(
                machine,
                request,
                move |request, loan, machine, inputs, time| {
                    Box::pin(async move {
                        dispatch_fallible_central_call(request, |body| async move {
                            let mut ids = ApplyingIds(inputs.ids.as_ref());
                            let mut context = central_engine_model::Context {
                                now: time,
                                ids: &mut ids,
                            };
                            let address = SessionRef {
                                machine_id: body.target_machine_id,
                                session_id: body.target_session_id.clone(),
                            };
                            let caller_central_session_id =
                                body.caller_session.central_session_id.clone();
                            let (row, label) = match authorize_prompt_target(
                                loan,
                                &machine,
                                body.caller_session,
                                &address,
                                &mut context,
                            )
                            .await?
                            {
                                Ok(pair) => pair,
                                Err(reason) => {
                                    return Ok(ExecutePromptSessionReply::Refused { reason });
                                }
                            };

                            let target = CreateSessionTarget {
                                organization_id: machine.organization_id().clone(),
                                machine_id: address.machine_id,
                                enrollment_id: row.enrollment_id,
                            };
                            let request = PromptSession {
                                caller_central_session_id,
                                operation_id: body.operation_id,
                                payload: body.payload,
                                delivery: body.delivery,
                                effort: body.effort,
                                target_session_id: body.target_session_id,
                                target_standing: standing(&row.state),
                            };
                            schedule(
                                &pending,
                                MacCall::PromptSession(Envelope {
                                    target,
                                    body: request,
                                }),
                                label,
                            );
                            Ok(ExecutePromptSessionReply::Refused {
                                reason: PromptRemoteSessionRefusal::Unavailable {},
                            })
                        })
                        .await
                        .map(|reply| SessionApplySuccess::Answered(Box::new(reply)))
                    })
                },
            )
            .await?;
        self.forward_after_commit(result, slot).await
    }

    pub(in super::super) async fn dispatch_read_remote_prompt_part(
        &self,
        machine: &ValidatedMachineConnection,
        request: Envelope<OrganizationId, ReadRemotePromptPart>,
    ) -> Result<CentralCallWork, StoreFailure> {
        let slot = PendingCall::default();
        let pending = slot.clone();
        let result = self
            .apply::<ReadRemotePromptPartRpc>(
                machine,
                request,
                move |request, loan, machine, inputs, time| {
                    Box::pin(async move {
                        dispatch_fallible_central_call(request, |body| async move {
                            let mut ids = ApplyingIds(inputs.ids.as_ref());
                            let mut context = central_engine_model::Context {
                                now: time,
                                ids: &mut ids,
                            };
                            let address = SessionRef {
                                machine_id: body.target_machine_id,
                                session_id: body.target_session_id.clone(),
                            };
                            let caller_central_session_id =
                                body.caller_session.central_session_id.clone();
                            let (row, label) = match authorize_prompt_target(
                                loan,
                                &machine,
                                body.caller_session,
                                &address,
                                &mut context,
                            )
                            .await?
                            {
                                Ok(pair) => pair,
                                Err(reason) => return Ok(ReadPromptPartReply::Refused { reason }),
                            };

                            let target = CreateSessionTarget {
                                organization_id: machine.organization_id().clone(),
                                machine_id: address.machine_id,
                                enrollment_id: row.enrollment_id,
                            };
                            let request = ReadPromptPart {
                                caller_central_session_id,
                                operation_id: body.operation_id,
                                offset: body.offset,
                            };
                            schedule(
                                &pending,
                                MacCall::ReadPromptPart(Envelope {
                                    target,
                                    body: request,
                                }),
                                label,
                            );
                            Ok(ReadPromptPartReply::Refused {
                                reason: PromptRemoteSessionRefusal::Unavailable {},
                            })
                        })
                        .await
                        .map(|reply| SessionApplySuccess::Answered(Box::new(reply)))
                    })
                },
            )
            .await?;
        self.forward_after_commit(result, slot).await
    }
    pub(in super::super) async fn dispatch_report_remote_prompt_outcome(
        &self,
        machine: &ValidatedMachineConnection,
        request: Envelope<OrganizationId, ReportRemotePromptOutcome>,
    ) -> Result<CentralCallWork, StoreFailure> {
        let slot = PendingCall::default();
        let pending = slot.clone();
        let result = self
            .apply::<ReportRemotePromptOutcomeRpc>(
                machine,
                request,
                move |request, loan, machine, _, _| {
                    Box::pin(async move {
                        dispatch_fallible_central_call(request, |body| async move {
                            use ReportRemotePromptOutcomeReply as Reply;
                            let mut service = SessionService::in_transaction(loan);
                            let org = machine.organization_id();
                            let reporting = SessionRef {
                                machine_id: machine.machine_id().clone(),
                                session_id: body.target_session_id,
                            };
                            use fleet_actor_identity::RemoteSessionDenial;
                            let caller = match service
                                .authorize_prompt_report(
                                    &machine,
                                    &reporting,
                                    &body.caller_central_session_id,
                                )
                                .await?
                            {
                                Ok(caller) => caller,
                                Err(RemoteSessionDenial::CallerNotReached) => {
                                    return Ok(Reply::CallerNotReached {});
                                }
                                Err(RemoteSessionDenial::CrossWorkspaceDenied) => {
                                    return Ok(Reply::CrossWorkspaceDenied {});
                                }
                                Err(_) => return Ok(Reply::NotAuthorized {}),
                            };
                            let target = CreateSessionTarget {
                                organization_id: org.clone(),
                                machine_id: caller.address.machine_id,
                                enrollment_id: caller.enrollment_id,
                            };
                            let body = DeliverRemotePromptOutcome {
                                target: reporting,
                                operation_id: body.operation_id,
                                outcome: body.outcome,
                            };
                            schedule(
                                &pending,
                                MacCall::DeliverRemotePromptOutcome(Envelope { target, body }),
                                String::new(),
                            );
                            Ok(Reply::CallerNotReached {})
                        })
                        .await
                        .map(|reply| SessionApplySuccess::Answered(Box::new(reply)))
                    })
                },
            )
            .await?;
        self.forward_after_commit(result, slot).await
    }
}

async fn authorize_prompt_target<T: fleet_lent_transaction::OrganizationTransaction>(
    loan: &mut T,
    machine: &ValidatedMachineConnection,
    proof: central_link_protocol::SessionRequestProof,
    address: &SessionRef,
    context: &mut central_engine_model::Context<'_>,
) -> Result<
    Result<(RegisteredSessionRecord, String), PromptRemoteSessionRefusal>,
    SessionApplyFailure,
>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<i64>: Type<T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    use PromptRemoteSessionRefusal as Refusal;
    use fleet_actor_identity::RemoteSessionDenial as Denial;
    let result = SessionService::in_transaction(loan)
        .authorize_prompt_target(
            machine,
            &proof.central_session_id,
            &PresentedSessionSecret::Secret {
                secret: proof.secret,
            },
            address,
            context,
        )
        .await?;
    Ok(result.map_err(|error| match error {
        Denial::CrossWorkspaceDenied => Refusal::CrossWorkspaceDenied {},
        Denial::NotFound => Refusal::NotFound {},
        Denial::NotAuthorized | Denial::CallerNotReached => Refusal::NotAuthorized {},
        Denial::WorkspaceNotAllowed => Refusal::WorkspaceNotAllowed {},
    }))
}
