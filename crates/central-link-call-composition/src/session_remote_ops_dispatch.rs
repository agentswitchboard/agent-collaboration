//! Verify and commit on the organization loan, then contact a Mac after the loan returns.
use super::{
    ApplyingIds, Arc, CentralCallWork, CentralTransaction, ColumnIndex, Database, Decode, Encode,
    EngineTime, Envelope, IntoArguments, OrganizationId, OrganizationLinkDispatcher,
    OrganizationSessionTransactions, SessionApplyFailure, SessionApplyFault, SessionApplySuccess,
    SessionService, StoreFailure, Type, TypedCallResult, ValidatedMachineConnection,
    dispatch_fallible_central_call,
};
use central_link_protocol::{
    CentralCallReply, MacCall, MacCallReply,
    session_create_rpc::CreateSessionTarget,
    session_remote_ops_rpc::{
        ControlRemoteSession, ControlRemoteSessionReply, ControlRemoteSessionRpc, ControlSession,
        ControlSessionReply, ControlSessionScope, DeliverRemotePromptOutcome,
        DeliverRemotePromptOutcomeReply, ExecutePromptSessionReply, ListWorkspaceSessions,
        ListWorkspaceSessionsReply, ListWorkspaceSessionsRpc, MachineSessionControlState,
        PromptRemoteSession, PromptRemoteSessionRefusal, PromptRemoteSessionRpc, PromptSession,
        ReadMachineSessionControlState, ReadMachineSessionControlStateReply,
        ReadMachineSessionControlStateRpc, ReadPromptPart, ReadPromptPartReply,
        ReadRemotePromptPart, ReadRemotePromptPartRpc, RemoteSessionAction, RemoteSessionStanding,
        ReportRemotePromptOutcome, ReportRemotePromptOutcomeReply, ReportRemotePromptOutcomeRpc,
        SavedSessionState, SessionAccessRefusal, SessionControlObservation, StagePromptPart,
        StagePromptPartReply, StageRemotePromptPart, StageRemotePromptPartRpc,
        WorkspaceSessionCursor, WorkspaceSessionSummary, WorkspaceSessionWindow,
    },
};
use fleet_actor_identity::{
    ListSessionsRequest, RegisteredSessionRecord, RegisteredSessionState as Standing,
    RemoteControlAction, RemoteControlDecision, SessionListCursor, SessionListError,
    SessionListMode, SessionListScope,
};
use fleet_identity_protocol::{PresentedSessionSecret, SessionSettlement, SessionTime};
use fleet_rpc::CallFailure;
use std::sync::Mutex;
use workspace_ids::{SessionRef, WorkspaceId};
#[path = "remote_prompt_dispatch.rs"]
mod remote_prompt_dispatch;

fn session_time(at: EngineTime) -> Result<SessionTime, SessionApplyFailure> {
    SessionTime::try_from(fleet_runtime_ports::stored_values::format_utc_millis(at))
        .map_err(|_| SessionApplyFailure::Terminal(SessionApplyFault::SessionTimeOutOfRange))
}

fn standing(state: &Standing) -> RemoteSessionStanding {
    match state {
        Standing::Active {} => RemoteSessionStanding::Active,
        Standing::Closed { .. } => RemoteSessionStanding::Closed,
        Standing::Ended { .. } => RemoteSessionStanding::Ended,
        Standing::Detached { .. } => RemoteSessionStanding::Detached,
    }
}

fn project_control(
    row: RegisteredSessionRecord,
) -> Result<MachineSessionControlState, SessionApplyFailure> {
    use MachineSessionControlState as State;
    let agent_session_id = row.address.session_id;
    let attachment_generation = row.attachment_generation;
    Ok(match row.state {
        Standing::Active {} => State::Open {
            agent_session_id,
            attachment_generation,
        },
        Standing::Closed { at } => State::Closed {
            agent_session_id,
            attachment_generation,
            closed_at: session_time(at)?,
        },
        Standing::Ended { cause, at } => State::Ended {
            agent_session_id,
            attachment_generation,
            settlement: SessionSettlement::Ended {
                cause,
                time: session_time(at)?,
            },
        },
        Standing::Detached { .. } => State::NotFound {},
    })
}

fn listing(
    request: &ListWorkspaceSessions,
    workspace_id: WorkspaceId,
) -> Option<ListSessionsRequest> {
    let scope = SessionListScope::Workspace {
        workspace_id: workspace_id.clone(),
        machine_id: request.machine_id.clone(),
    };
    let mode = match request.mode {
        WorkspaceSessionWindow::LastThirtyDays => SessionListMode::LastThirtyDays,
        WorkspaceSessionWindow::All => SessionListMode::All,
    };
    let cursor = if let Some(cursor) = &request.cursor {
        if cursor.workspace_id != workspace_id
            || cursor.mode != request.mode
            || cursor.machine_id != request.machine_id
        {
            return None;
        }
        Some(SessionListCursor {
            scope: scope.clone(),
            mode,
            window_anchored_at: cursor.anchored_at.as_str().parse().ok()?,
            last_registered_at: cursor.registered_at.as_str().parse().ok()?,
            last_session_id: cursor.central_session_id.clone(),
        })
    } else {
        None
    };
    Some(ListSessionsRequest {
        scope,
        mode,
        page_size: request.limit.get().try_into().ok()?,
        cursor,
    })
}

fn list_reply(
    request: ListWorkspaceSessions,
    workspace_id: WorkspaceId,
    now: EngineTime,
    page: fleet_actor_identity::ListSessionsPage,
) -> Result<ListWorkspaceSessionsReply, SessionApplyFailure> {
    let anchored_at = match request.cursor {
        Some(cursor) => cursor.anchored_at,
        None => session_time(now)?,
    };
    let mut used = 4096usize;
    let mut sessions = Vec::new();
    let mut more = page.next_cursor.is_some();
    for row in page.sessions {
        let summary = WorkspaceSessionSummary {
            machine_id: row.address.machine_id,
            session_id: row.address.session_id,
            central_session_id: row.session_id,
            agent_program: row.agent_program,
            session_kind: row.kind,
            registered_at: session_time(row.registered_at)?,
            standing: standing(&row.state),
        };
        used += serde_json::to_vec(&summary)
            .map_err(|_| StoreFailure::Unavailable)?
            .len()
            + 1;
        if used > central_link_protocol::LINK_MAX_EGRESS_TEXT_BYTES {
            more = true;
            break;
        }
        sessions.push(summary);
    }
    let next_cursor = if more {
        let last = sessions.last().ok_or(StoreFailure::Unavailable)?;
        Some(WorkspaceSessionCursor {
            workspace_id,
            machine_id: request.machine_id,
            mode: request.mode,
            anchored_at,
            registered_at: last.registered_at.clone(),
            central_session_id: last.central_session_id.clone(),
        })
    } else {
        None
    };
    Ok(ListWorkspaceSessionsReply::Listed {
        sessions,
        next_cursor,
        skipped_rows: page
            .skipped
            .count()
            .try_into()
            .map_err(|_| StoreFailure::Unavailable)?,
    })
}

struct Outbound {
    call: MacCall,
    label: String,
}

type PendingCall = Arc<Mutex<Option<Outbound>>>;

fn schedule(slot: &PendingCall, call: MacCall, label: String) {
    *slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Outbound { call, label });
}

fn update_failure(error: CallFailure, label: String) -> PromptRemoteSessionRefusal {
    match error {
        CallFailure::VocabularyTooOld => PromptRemoteSessionRefusal::MachineRequiresUpdate {
            machine_label: label,
        },
        CallFailure::NeverReached => PromptRemoteSessionRefusal::MachineOffline {},
        CallFailure::AnswerLost => PromptRemoteSessionRefusal::Unavailable {},
    }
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
    pub(super) async fn dispatch_read_machine_session_control_state(
        &self,
        machine: &ValidatedMachineConnection,
        request: Envelope<OrganizationId, ReadMachineSessionControlState>,
    ) -> Result<CentralCallWork, StoreFailure> {
        self.apply::<ReadMachineSessionControlStateRpc>(
            machine,
            request,
            |request, loan, machine, _, _| {
                Box::pin(async move {
                    dispatch_fallible_central_call(request, |body| async move {
                        let ids = body.central_session_ids();
                        let rows = SessionService::in_transaction(loan)
                            .machine_session_control_states(&machine, ids)
                            .await?;
                        let states = ids
                            .iter()
                            .cloned()
                            .zip(rows)
                            .map(|(central_session_id, row)| {
                                let state = match row {
                                    Ok(Some(record)) => project_control(record)?,
                                    Ok(None) => MachineSessionControlState::NotFound {},
                                    Err(_) => MachineSessionControlState::Unreadable {},
                                };
                                Ok(SessionControlObservation {
                                    central_session_id,
                                    state,
                                })
                            })
                            .collect::<Result<_, SessionApplyFailure>>()?;
                        Ok(ReadMachineSessionControlStateReply { states })
                    })
                    .await
                    .map(|reply| SessionApplySuccess::Answered(Box::new(reply)))
                })
            },
        )
        .await
        .map(CentralCallWork::from)
    }

    pub(super) async fn dispatch_list_workspace_sessions(
        &self,
        machine: &ValidatedMachineConnection,
        request: Envelope<OrganizationId, ListWorkspaceSessions>,
    ) -> Result<CentralCallWork, StoreFailure> {
        self.apply::<ListWorkspaceSessionsRpc>(
            machine,
            request,
            |request, loan, machine, inputs, time| {
                Box::pin(async move {
                    dispatch_fallible_central_call(request, |body| async move {
                        let refused = |reason| Ok(ListWorkspaceSessionsReply::Refused { reason });
                        let mut service = SessionService::in_transaction(loan);
                        let mut ids = ApplyingIds(inputs.ids.as_ref());
                        let mut context = central_engine_model::Context {
                            now: time,
                            ids: &mut ids,
                        };
                        let workspace = match service
                            .authorize_workspace_listing(
                                &machine,
                                &body.caller_session.central_session_id,
                                &PresentedSessionSecret::Secret {
                                    secret: body.caller_session.secret.clone(),
                                },
                                body.workspace_id.as_ref(),
                                &mut context,
                            )
                            .await?
                        {
                            Ok(value) => value,
                            Err(
                                fleet_actor_identity::RemoteSessionDenial::CrossWorkspaceDenied,
                            ) => return refused(SessionAccessRefusal::CrossWorkspaceDenied {}),
                            Err(_) => return refused(SessionAccessRefusal::NotAuthorized {}),
                        };
                        let Some(query) = listing(&body, workspace.clone()) else {
                            return refused(SessionAccessRefusal::InvalidCursor {});
                        };
                        match service
                            .list_sessions(machine.organization_id(), query, time)
                            .await
                        {
                            Ok(page) => list_reply(body, workspace, time, page),
                            Err(SessionListError::Store(error)) => Err(error.into()),
                            Err(_) => refused(SessionAccessRefusal::InvalidCursor {}),
                        }
                    })
                    .await
                    .map(|reply| SessionApplySuccess::Answered(Box::new(reply)))
                })
            },
        )
        .await
        .map(CentralCallWork::from)
    }

    pub(super) async fn dispatch_control_remote_session(
        &self,
        machine: &ValidatedMachineConnection,
        request: Envelope<OrganizationId, ControlRemoteSession>,
    ) -> Result<CentralCallWork, StoreFailure> {
        let slot = PendingCall::default();
        let pending = slot.clone();
        let result = self
            .apply::<ControlRemoteSessionRpc>(
                machine,
                request,
                move |request, loan, machine, inputs, time| {
                    Box::pin(async move {
                        dispatch_fallible_central_call(request, |body| async move {
                            let mut service = SessionService::in_transaction(loan);
                            let mut ids = ApplyingIds(inputs.ids.as_ref());
                            let mut context = central_engine_model::Context {
                                now: time,
                                ids: &mut ids,
                            };
                            let target = SessionRef {
                                machine_id: body.target_machine_id,
                                session_id: body.target_session_id,
                            };
                            let action = match body.action {
                                RemoteSessionAction::Close => RemoteControlAction::Close,
                                RemoteSessionAction::Reopen => RemoteControlAction::Reopen,
                            };
                            let decision = service
                                .control_remote_session(
                                    &machine,
                                    &body.caller_session.central_session_id,
                                    &PresentedSessionSecret::Secret {
                                        secret: body.caller_session.secret,
                                    },
                                    &target,
                                    action,
                                    &mut context,
                                )
                                .await?;
                            let reason = match decision {
                                RemoteControlDecision::Saved {
                                    session_id,
                                    enrollment_id,
                                    closed_at,
                                } => {
                                    let scope = ControlSessionScope::Single {
                                        central_session_id: session_id,
                                        target_session_id: target.session_id,
                                    };
                                    let target = CreateSessionTarget {
                                        organization_id: machine.organization_id().clone(),
                                        machine_id: target.machine_id,
                                        enrollment_id,
                                    };
                                    schedule(
                                        &pending,
                                        MacCall::ControlSession(Envelope {
                                            target,
                                            body: ControlSession { scope },
                                        }),
                                        String::new(),
                                    );
                                    let state = match closed_at {
                                        Some(closed_at) => SavedSessionState::Closed { closed_at },
                                        None => SavedSessionState::Open {},
                                    };
                                    return Ok(ControlRemoteSessionReply::Saved {
                                        state,
                                        target_notified: false,
                                    });
                                }
                                RemoteControlDecision::NotAuthorized => {
                                    SessionAccessRefusal::NotAuthorized {}
                                }
                                RemoteControlDecision::NotFound => {
                                    SessionAccessRefusal::NotFound {}
                                }
                                RemoteControlDecision::SessionEnded => {
                                    SessionAccessRefusal::SessionEnded {}
                                }
                                RemoteControlDecision::CrossWorkspaceDenied => {
                                    SessionAccessRefusal::CrossWorkspaceDenied {}
                                }
                            };
                            Ok(ControlRemoteSessionReply::Refused { reason })
                        })
                        .await
                        .map(|reply| SessionApplySuccess::Answered(Box::new(reply)))
                    })
                },
            )
            .await?;
        self.forward_after_commit(result, slot).await
    }

    async fn forward_after_commit(
        &self,
        mut result: TypedCallResult<CentralCallReply>,
        slot: PendingCall,
    ) -> Result<CentralCallWork, StoreFailure> {
        let pending = slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let (TypedCallResult::Answered { reply }, Some(Outbound { call, label })) =
            (&mut result, pending)
        {
            let answer = self
                .remote_create_transport
                .execute_session_call(call)
                .await;
            match (reply, answer) {
                (
                    CentralCallReply::ControlRemoteSession(saved),
                    Ok(MacCallReply::ControlSession(answer)),
                ) => {
                    if let ControlRemoteSessionReply::Saved {
                        target_notified, ..
                    } = &mut saved.body
                    {
                        *target_notified = matches!(answer.body, ControlSessionReply::Synced {});
                    }
                }
                (
                    CentralCallReply::StageRemotePromptPart(out),
                    Ok(MacCallReply::StagePromptPart(answer)),
                ) => out.body = answer.body,
                (
                    CentralCallReply::PromptRemoteSession(out),
                    Ok(MacCallReply::PromptSession(answer)),
                ) => out.body = answer.body,
                (
                    CentralCallReply::ReadRemotePromptPart(out),
                    Ok(MacCallReply::ReadPromptPart(answer)),
                ) => out.body = answer.body,
                (
                    CentralCallReply::ReportRemotePromptOutcome(out),
                    Ok(MacCallReply::DeliverRemotePromptOutcome(answer)),
                ) => {
                    if matches!(answer.body, DeliverRemotePromptOutcomeReply::Delivered {}) {
                        out.body = ReportRemotePromptOutcomeReply::Delivered {};
                    }
                }
                (CentralCallReply::StageRemotePromptPart(out), Err(error)) => {
                    out.body = StagePromptPartReply::Refused {
                        reason: update_failure(error, label),
                    }
                }
                (CentralCallReply::PromptRemoteSession(out), Err(error)) => {
                    out.body = ExecutePromptSessionReply::Refused {
                        reason: update_failure(error, label),
                    }
                }
                (CentralCallReply::ReadRemotePromptPart(out), Err(error)) => {
                    out.body = ReadPromptPartReply::Refused {
                        reason: update_failure(error, label),
                    }
                }
                (
                    CentralCallReply::ControlRemoteSession(_)
                    | CentralCallReply::ReportRemotePromptOutcome(_),
                    Err(_),
                ) => {}
                _ => return Err(StoreFailure::AnswerLost),
            }
        }
        Ok(result.into())
    }
}
