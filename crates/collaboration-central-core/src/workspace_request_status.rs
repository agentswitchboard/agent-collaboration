//! Read a retained decision from the ledger that owned the original write.
use crate::WorkspaceCaller;
use crate::{
    WorkspaceRuntime, engine_admin_types::EngineAdminResult,
    organization_admin_contract::OrganizationAdminResult,
};
use central_link_protocol::{
    MachineLinkCloseCode, ReplyPayload, RequestRefusal, RequestScope, RequestStatusAnswer,
    RequestStatusQuery, SessionRequestProof,
};
use central_storage::{ReadOutcome, StoreFailure};
use fleet_contracts::{
    ReadWorkspaceRequestStatus, RetainedWorkspaceStatus, RetainedWriteAnswer,
    WorkspaceServiceClient, WorkspaceServiceProtocol, WorkspaceServiceRpc, WorkspaceStatusFailure,
};
use fleet_request_log::lookup_organization_request;
use fleet_rpc::{CallError, Transport};
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_runtime_ports::{
    stored_values::{json, string},
    workspace_decode_error::corrupt,
};
use workspace_model::{
    ActorIdentityId, WorkspaceAnswer, WorkspaceReply, WorkspaceResult,
    central_mail::CentralMailResult,
};

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum OrganizationDecision {
    Workspace(WorkspaceResult),
    Mail(CentralMailResult),
    PrivateAdmin(OrganizationAdminResult),
    EngineAdmin(EngineAdminResult),
}

fn retained_organization_decision(
    rows: &ReadOutcome,
    caller: &ActorIdentityId,
) -> Result<Option<OrganizationDecision>, StoreFailure> {
    let row = match rows.rows.as_slice() {
        [] => return Ok(None),
        [row] => row,
        _ => return Err(corrupt("request log request_id")),
    };
    let stored_actor: ActorIdentityId = string(rows, row, "caller")?
        .parse()
        .map_err(|_| corrupt("request log caller"))?;
    if &stored_actor != caller {
        return Ok(None);
    }
    json(string(rows, row, "answer")?, "runtime_request_log.answer").map(Some)
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// Status never re-applies the original operation or creates an identity.
    pub async fn status_for_link_caller(
        &self,
        connection: crate::ValidatedMachineConnection,
        caller: workspace_model::Caller,
        query: &RequestStatusQuery,
        session_proof: Option<SessionRequestProof>,
    ) -> Result<RequestStatusAnswer, StoreFailure>
    where
        Stores: Transport<WorkspaceServiceProtocol>,
    {
        let caller =
            match crate::WorkspaceCaller::from_machine_link(connection, caller, session_proof) {
                Ok(caller) => caller,
                Err(reason) => {
                    return Ok(RequestStatusAnswer::Refused(RequestRefusal::Workspace(
                        reason,
                    )));
                }
            };
        match self.request_status(&caller, query).await {
            Err(StoreFailure::Unavailable | StoreFailure::AnswerLost) => {
                Ok(RequestStatusAnswer::CentralUnavailable {})
            }
            result => result,
        }
    }

    pub async fn request_status(
        &self,
        caller: &WorkspaceCaller,
        query: &RequestStatusQuery,
    ) -> Result<RequestStatusAnswer, StoreFailure>
    where
        Stores: Transport<WorkspaceServiceProtocol>,
    {
        let _turn = self.execution.take_central_turn().await;
        let checked = match self.authenticate_request_session(caller).await {
            Ok(Ok(actor)) => actor,
            Ok(Err(reason)) => {
                return Ok(RequestStatusAnswer::Refused(RequestRefusal::Workspace(
                    reason,
                )));
            }
            Err(crate::ApplyingRequestFailure::Store(error)) => return Err(error),
            Err(crate::ApplyingRequestFailure::Authority(MachineLinkCloseCode::Expired)) => {
                return Ok(RequestStatusAnswer::CentralUnavailable {});
            }
            Err(crate::ApplyingRequestFailure::Authority(
                MachineLinkCloseCode::Revoked | MachineLinkCloseCode::Inactive,
            )) => {
                return Ok(RequestStatusAnswer::Refused(RequestRefusal::Workspace(
                    workspace_model::RefusalReason::MachineRevoked,
                )));
            }
        };
        let scope_workspace = match &query.scope {
            RequestScope::Organization => None,
            RequestScope::Workspace(workspace) => Some(workspace),
        };
        if self
            .access()
            .admit_workspace(
                self,
                caller.caller(),
                caller.connection().attachment_ref(),
                scope_workspace,
            )
            .await?
            .is_err()
        {
            return Ok(RequestStatusAnswer::NotFound);
        }
        let (actor, confirmation) = match checked {
            Some(session) => (Some(session.actor), session.confirmation),
            None => (
                self.access().existing_caller_actor(caller.caller()).await?,
                None,
            ),
        };
        let Some(actor) = actor else {
            return Ok(RequestStatusAnswer::NotFound);
        };
        if let Some(workspace) = scope_workspace
            && let Some((proposer, entry_id)) = self
                .owner_decision_for_workspace_request(workspace, &query.request_id)
                .await?
        {
            if proposer.as_str() != actor.as_str() {
                return Ok(RequestStatusAnswer::NotFound);
            }
            self.confirm_request_session(confirmation).await?;
            return Ok(RequestStatusAnswer::Answered(ReplyPayload::Workspace(
                WorkspaceReply {
                    result: WorkspaceResult::Done(WorkspaceAnswer::OwnerDecisionProposed {
                        entry_id,
                    }),
                    actors: vec![],
                },
            )));
        }
        let cutoff = self.execution.now()? - chrono::Duration::hours(24);
        let decision = if let Some(workspace) = scope_workspace {
            let workspace =
                WorkspaceServiceClient::new(workspace.clone(), self.execution.workspace_stores());
            match workspace
                .read_request_status(ReadWorkspaceRequestStatus {
                    request_id: query.request_id.clone(),
                    actor,
                    cutoff,
                })
                .await
                .map_err(|failure| match failure {
                    CallError::NeverReached
                    | CallError::Service(WorkspaceStatusFailure::Unavailable) => {
                        StoreFailure::Unavailable
                    }
                    CallError::AnswerLost => StoreFailure::AnswerLost,
                    CallError::Service(WorkspaceStatusFailure::Corrupt) => {
                        corrupt("request log answer")
                    }
                })? {
                RetainedWorkspaceStatus::NotFound => None,
                RetainedWorkspaceStatus::Refused(reason) => Some(OrganizationDecision::Workspace(
                    WorkspaceResult::Refused(reason),
                )),
                RetainedWorkspaceStatus::Done(answer) => Some(OrganizationDecision::Workspace(
                    WorkspaceResult::Done(public_workspace_answer(*answer)),
                )),
                RetainedWorkspaceStatus::ItemNotFound { workspace_id, item } => {
                    Some(OrganizationDecision::Workspace(WorkspaceResult::NotFound {
                        workspace_id,
                        item,
                    }))
                }
            }
        } else {
            let rows = self
                .execution
                .statement_host()
                .read(lookup_organization_request(
                    &query.request_id,
                    &cutoff.to_rfc3339(),
                ))
                .await?;
            retained_organization_decision(&rows, &actor)?
        };
        let answer = match decision {
            None
            | Some(OrganizationDecision::PrivateAdmin(
                OrganizationAdminResult::Applied { .. } | OrganizationAdminResult::Refused { .. },
            ))
            | Some(OrganizationDecision::EngineAdmin(
                EngineAdminResult::EngineRetried {}
                | EngineAdminResult::EngineDiscarded {}
                | EngineAdminResult::Refused { .. },
            )) => RequestStatusAnswer::NotFound,
            Some(OrganizationDecision::Workspace(WorkspaceResult::Refused(reason))) => {
                RequestStatusAnswer::Refused(RequestRefusal::Workspace(reason))
            }
            Some(OrganizationDecision::Mail(CentralMailResult::Refused(reason))) => {
                RequestStatusAnswer::Refused(RequestRefusal::Mail(reason))
            }
            Some(OrganizationDecision::Workspace(
                result @ (WorkspaceResult::Done(_) | WorkspaceResult::NotFound { .. }),
            )) => {
                let actors = self
                    .presented_actor_views(
                        scope_workspace,
                        fleet_contracts::ActorDisplaySurface::RequestStatus,
                        crate::workspace_item_reads::actor_ids(&result),
                    )
                    .await?;
                RequestStatusAnswer::Answered(ReplyPayload::Workspace(WorkspaceReply {
                    result,
                    actors,
                }))
            }
            Some(OrganizationDecision::Mail(result @ CentralMailResult::Done(_))) => {
                RequestStatusAnswer::Answered(ReplyPayload::Mail(result))
            }
            Some(
                OrganizationDecision::Workspace(
                    WorkspaceResult::Conflict
                    | WorkspaceResult::OutcomeUnknown
                    | WorkspaceResult::CentralUnavailable,
                )
                | OrganizationDecision::Mail(
                    CentralMailResult::Conflict
                    | CentralMailResult::OutcomeUnknown
                    | CentralMailResult::CentralUnavailable,
                )
                | OrganizationDecision::EngineAdmin(
                    EngineAdminResult::EngineHealth { .. }
                    | EngineAdminResult::EngineRetired { .. },
                ),
            ) => {
                return Err(corrupt("request log answer"));
            }
        };
        self.confirm_request_session(confirmation).await?;
        Ok(answer)
    }
}

fn public_workspace_answer(answer: RetainedWriteAnswer) -> WorkspaceAnswer {
    match answer {
        RetainedWriteAnswer::Created { item, position } => {
            WorkspaceAnswer::Created { item, position }
        }
        RetainedWriteAnswer::Updated { item, position } => {
            WorkspaceAnswer::Updated { item, position }
        }
        RetainedWriteAnswer::Removed { item, position } => {
            WorkspaceAnswer::Removed { item, position }
        }
        RetainedWriteAnswer::Marked { scope, through } => {
            WorkspaceAnswer::Marked { scope, through }
        }
        RetainedWriteAnswer::Unchanged { item } => WorkspaceAnswer::Unchanged { item },
    }
}
