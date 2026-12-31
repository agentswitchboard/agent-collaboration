//! Existing on-machine lifecycle transactions.
use super::{
    ApplyingIds, CentralCall, CentralCallWork, CentralObservation, CentralTransaction,
    CloseSessionRpc, ColumnIndex, Database, Decode, ENDED_SESSIONS_PAGE_BYTES, Encode,
    EndedSessionsSinceRpc, IntoArguments, ListClosedMachineSessionsRpc, OrganizationLinkDispatcher,
    OrganizationSessionTransactions, PromoteEphemeralSessionRpc, ReopenSessionRpc,
    SessionApplySuccess, SessionService, StoreFailure, StoredList, Type, UpdateSessionTitleRpc,
    ValidatedMachineConnection, dispatch_fallible_central_call, session_reply,
};
use central_link_protocol::{CentralCallReply, TypedCallResult};
use fleet_identity_protocol::{CloseFleetSessionReply, ReopenFleetSessionReply};

fn committed_session_control(result: TypedCallResult<CentralCallReply>) -> CentralCallWork {
    let mut work = CentralCallWork::from(result);
    if let Ok(TypedCallResult::Answered { reply }) = &work.result {
        let changed = match reply {
            CentralCallReply::CloseSession(envelope) => match &envelope.body {
                CloseFleetSessionReply::Closed {
                    central_session_id,
                    address,
                    ..
                } => Some((&envelope.target, central_session_id, address)),
                _ => None,
            },
            CentralCallReply::ReopenSession(envelope) => match &envelope.body {
                ReopenFleetSessionReply::Reopened {
                    central_session_id,
                    address,
                } => Some((&envelope.target, central_session_id, address)),
                _ => None,
            },
            _ => None,
        };
        if let Some((org, id, address)) = changed {
            work.machine_change_notices.push(
                collaboration_central_core::CommittedMachineChangeNotice::session_control(
                    org.clone(),
                    address.machine_id.clone(),
                    id.clone(),
                ),
            );
        }
    }
    work
}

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
    pub(super) async fn dispatch_saved_session(
        &self,
        machine: &ValidatedMachineConnection,
        request: CentralCall,
    ) -> Result<CentralCallWork, StoreFailure> {
        match request {
            CentralCall::CloseSession(request) => self
                .apply::<CloseSessionRpc>(
                    machine,
                    request,
                    |request, loan, machine, inputs, time| {
                        Box::pin(async move {
                            collaboration_central_core::dispatch_fallible_correlated_central_call(
                                request,
                                |body| async {
                                    let mut service = SessionService::in_transaction(loan);
                                    let mut ids = ApplyingIds(inputs.ids.as_ref());
                                    let mut context = central_engine_model::Context {
                                        now: time,
                                        ids: &mut ids,
                                    };
                                    let result =
                                        service.close_session(&machine, body, &mut context).await;
                                    session_reply(result)
                                },
                            )
                            .await
                            .map(|reply| SessionApplySuccess::Answered(Box::new(reply)))
                        })
                    },
                )
                .await
                .map(committed_session_control),
            CentralCall::ReopenSession(request) => self
                .apply::<ReopenSessionRpc>(
                    machine,
                    request,
                    |request, loan, machine, inputs, time| {
                        Box::pin(async move {
                            collaboration_central_core::dispatch_fallible_correlated_central_call(
                                request,
                                |body| async {
                                    let mut service = SessionService::in_transaction(loan);
                                    let mut ids = ApplyingIds(inputs.ids.as_ref());
                                    let mut context = central_engine_model::Context {
                                        now: time,
                                        ids: &mut ids,
                                    };
                                    let result =
                                        service.reopen_session(&machine, body, &mut context).await;
                                    session_reply(result)
                                },
                            )
                            .await
                            .map(|reply| SessionApplySuccess::Answered(Box::new(reply)))
                        })
                    },
                )
                .await
                .map(committed_session_control),
            CentralCall::ListClosedMachineSessions(request) => self
                .apply::<ListClosedMachineSessionsRpc>(
                    machine,
                    request,
                    |request, loan, machine, _inputs, _time| {
                        Box::pin(async move {
                            dispatch_fallible_central_call(request, |body| async {
                                let mut service = SessionService::in_transaction(loan);
                                let result = service
                                    .list_closed_machine_sessions(
                                        &machine,
                                        body,
                                        ENDED_SESSIONS_PAGE_BYTES,
                                    )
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
                                    inputs.observer.observe(
                                        CentralObservation::UnreadableStoredRows {
                                            list: StoredList::EndedSessionsSince,
                                            skipped,
                                        },
                                    );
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
            CentralCall::PromoteEphemeralSession(request) => self
                .apply::<PromoteEphemeralSessionRpc>(
                    machine,
                    request,
                    |request, loan, machine, _inputs, time| {
                        Box::pin(async move {
                            dispatch_fallible_central_call(request, |body| async {
                                let mut service = SessionService::in_transaction(loan);
                                session_reply(
                                    service
                                        .promote_ephemeral_session(&machine, body, time)
                                        .await,
                                )
                            })
                            .await
                            .map(|reply| SessionApplySuccess::Answered(Box::new(reply)))
                        })
                    },
                )
                .await
                .map(CentralCallWork::from),

            _ => Err(StoreFailure::Unavailable),
        }
    }
}
