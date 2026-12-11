//! Held-turn command execution for Workspace bots (`actor_workspace_bots`), isolated internal
//! bot sessions, and workspace-anchored approval provenance (`workspace-collaboration/DEL-02`,
//! `R3`, `M2`, `D2`).
use crate::WorkspaceRuntime;
use crate::workspace_bot_store as bot_store;
use crate::workspace_collaboration_store as collab_store;
use central_storage::{AlarmUpdate, BatchOutcome, GuardedStatement, StatementBatch, StoreFailure};
use fleet_runtime_ports::{
    CentralStore, WorkspaceStores,
    stored_values::{json, string},
    workspace_decode_error::corrupt,
};
use std::collections::BTreeSet;
use workspace_ids::{
    ApprovalRequestId, BotSessionId, PersonId, RequestId, WorkspaceBotId, WorkspaceId,
};
use workspace_model::workspace_bot_wire::{
    BotHarnessSubmission, WorkspaceBotAnswer, WorkspaceBotCommand, WorkspaceBotOperation,
    WorkspaceBotRefusal, WorkspaceBotResult,
};
use workspace_model::workspace_collaboration_wire::CollaborationCaller;
use workspace_model::{Identity, PostText, ResourceName, Timestamp};
use workspace_rules::workspace_bot_rules::{
    apply_workspace_bot_revocation, build_registered_workspace_bot,
    build_workspace_bot_approval_provenance, end_workspace_bot_internal_session,
    start_workspace_bot_internal_session, validate_workspace_bot_registration,
};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// Execute one Workspace bot command; only a mutation takes the
    /// organization's central turn.
    pub async fn execute_workspace_bot(
        &self,
        command: WorkspaceBotCommand,
    ) -> Result<WorkspaceBotResult, StoreFailure> {
        let _turn = match command.operation.mutation_request_id() {
            Some(_) => Some(self.execution.take_central_turn().await),
            None => None,
        };
        let now = self.execution.now()?;
        self.execute_workspace_bot_held(command, Vec::new(), now, None)
            .await
    }

    /// Execute one Workspace bot command while already holding the central turn,
    /// prepending optional person/organization floor guards to any atomic commit.
    /// With `visible`, reads see only bots in those workspaces: a bot elsewhere
    /// answers like a missing one and lists skip it before their page is cut.
    pub(crate) async fn execute_workspace_bot_held(
        &self,
        command: WorkspaceBotCommand,
        floor_guards: Vec<GuardedStatement>,
        now: Timestamp,
        visible: Option<&BTreeSet<WorkspaceId>>,
    ) -> Result<WorkspaceBotResult, StoreFailure> {
        let sees = |workspace: &WorkspaceId| visible.is_none_or(|set| set.contains(workspace));
        let person_id = match &command.caller {
            CollaborationCaller::Person { person_id } => person_id.clone(),
            CollaborationCaller::Session { .. } => {
                return Ok(WorkspaceBotResult::Refused {
                    refusal: WorkspaceBotRefusal::PersonCallerRequired {},
                });
            }
        };

        match &command.operation {
            WorkspaceBotOperation::GetBot { bot_id } => {
                let Some(bot) =
                    bot_store::read_workspace_bot_by_id(self.execution.statement_host(), bot_id)
                        .await?
                        .filter(|bot| sees(bot.workspace_id()))
                else {
                    return Ok(WorkspaceBotResult::Refused {
                        refusal: WorkspaceBotRefusal::BotNotFound {
                            bot_id: bot_id.clone(),
                        },
                    });
                };
                Ok(WorkspaceBotResult::Done {
                    answer: WorkspaceBotAnswer::Bot { bot: Box::new(bot) },
                })
            }
            WorkspaceBotOperation::ListBots {
                workspace_id,
                state,
                limit,
                after_bot_id,
            } => {
                let mut bots = bot_store::list_workspace_bots(
                    self.execution.statement_host(),
                    workspace_id.as_ref(),
                    *state,
                    after_bot_id.as_ref(),
                    limit.get().saturating_add(1),
                    sees,
                )
                .await?;
                let has_more = bots.len() > usize::from(limit.get());
                if has_more {
                    bots.truncate(usize::from(limit.get()));
                }
                let next_after_bot_id = has_more
                    .then(|| bots.last().map(|item| item.bot_id().clone()))
                    .flatten();
                Ok(WorkspaceBotResult::Done {
                    answer: WorkspaceBotAnswer::BotsListed {
                        limit: *limit,
                        after_bot_id: after_bot_id.clone(),
                        bots,
                        next_after_bot_id,
                    },
                })
            }
            WorkspaceBotOperation::ListInternalSessions {
                bot_id,
                limit,
                after_bot_session_id,
            } => {
                if bot_store::read_workspace_bot_by_id(self.execution.statement_host(), bot_id)
                    .await?
                    .filter(|bot| sees(bot.workspace_id()))
                    .is_none()
                {
                    return Ok(WorkspaceBotResult::Refused {
                        refusal: WorkspaceBotRefusal::BotNotFound {
                            bot_id: bot_id.clone(),
                        },
                    });
                }
                let mut sessions = bot_store::list_bot_internal_sessions(
                    self.execution.statement_host(),
                    bot_id,
                    after_bot_session_id.as_ref(),
                    limit.get().saturating_add(1),
                )
                .await?;
                let has_more = sessions.len() > usize::from(limit.get());
                if has_more {
                    sessions.truncate(usize::from(limit.get()));
                }
                let next_after_bot_session_id = has_more
                    .then(|| sessions.last().map(|item| item.bot_session_id().clone()))
                    .flatten();
                Ok(WorkspaceBotResult::Done {
                    answer: WorkspaceBotAnswer::InternalSessionsListed {
                        limit: *limit,
                        after_bot_session_id: after_bot_session_id.clone(),
                        sessions,
                        next_after_bot_session_id,
                    },
                })
            }
            WorkspaceBotOperation::ListBotApprovals {
                bot_id,
                workspace_id,
                limit,
                after_approval_request_id,
            } => {
                let mut approvals = bot_store::list_bot_approval_requests(
                    self.execution.statement_host(),
                    bot_id.as_ref(),
                    workspace_id.as_ref(),
                    after_approval_request_id.as_ref(),
                    limit.get().saturating_add(1),
                    visible,
                )
                .await?;
                let has_more = approvals.len() > usize::from(limit.get());
                if has_more {
                    approvals.truncate(usize::from(limit.get()));
                }
                let next_after_approval_request_id = has_more
                    .then(|| {
                        approvals
                            .last()
                            .map(|item| item.approval_request_id().clone())
                    })
                    .flatten();
                Ok(WorkspaceBotResult::Done {
                    answer: WorkspaceBotAnswer::ApprovalsListed {
                        limit: *limit,
                        after_approval_request_id: after_approval_request_id.clone(),
                        approvals,
                        next_after_approval_request_id,
                    },
                })
            }
            WorkspaceBotOperation::RegisterBot { request_id, .. }
            | WorkspaceBotOperation::RevokeBot { request_id, .. }
            | WorkspaceBotOperation::StartInternalSession { request_id, .. }
            | WorkspaceBotOperation::EndInternalSession { request_id, .. }
            | WorkspaceBotOperation::RaiseBotApproval { request_id, .. } => {
                let request_id = request_id.clone();
                self.execute_workspace_bot_write_held(
                    person_id,
                    request_id,
                    command.caller,
                    command.operation,
                    floor_guards,
                    now,
                )
                .await
            }
        }
    }

    async fn execute_workspace_bot_write_held(
        &self,
        person_id: PersonId,
        request_id: RequestId,
        caller: CollaborationCaller,
        operation: WorkspaceBotOperation,
        floor_guards: Vec<GuardedStatement>,
        now: Timestamp,
    ) -> Result<WorkspaceBotResult, StoreFailure> {
        let digest = fleet_runtime::workspace_request_log::digest(&operation)?;
        let cutoff = (now - chrono::Duration::hours(24)).to_rfc3339();
        let identity = Identity::Person {
            person_id: person_id.clone(),
        };
        let existing_rows = self
            .execution
            .statement_host()
            .read(fleet_request_log::lookup_organization_request(
                &request_id,
                &cutoff,
            ))
            .await?;
        if let Some(row) = existing_rows.rows.first() {
            let actor = self
                .access()
                .read_existing_identity_actor(&identity)
                .await?;
            if actor.as_ref().map(|actor| actor.as_str())
                != Some(string(&existing_rows, row, "caller")?)
                || string(&existing_rows, row, "content_digest")? != digest
            {
                return Ok(WorkspaceBotResult::Refused {
                    refusal: WorkspaceBotRefusal::RequestIdReused {},
                });
            }
            let answer: WorkspaceBotResult = json(
                string(&existing_rows, row, "answer")?,
                "runtime_request_log.answer",
            )?;
            if matches!(
                answer,
                WorkspaceBotResult::Conflict {}
                    | WorkspaceBotResult::OutcomeUnknown {}
                    | WorkspaceBotResult::CentralUnavailable {}
            ) {
                return Err(corrupt("runtime_request_log.answer"));
            }
            return Ok(answer);
        }

        let actor = self.plan_verified_person_actor(&person_id, now).await?;
        let planned = match operation {
            WorkspaceBotOperation::RegisterBot {
                request_id,
                home_workspaces,
                display_name,
                harness_kind,
            } => {
                self.plan_register_bot_held(
                    request_id,
                    caller,
                    home_workspaces,
                    display_name,
                    harness_kind,
                    now,
                )
                .await?
            }
            WorkspaceBotOperation::RevokeBot { request_id, bot_id } => {
                self.plan_revoke_bot_held(request_id, caller, bot_id, now)
                    .await?
            }
            WorkspaceBotOperation::StartInternalSession { request_id, bot_id } => {
                self.plan_start_internal_session_held(request_id, bot_id, now)
                    .await?
            }
            WorkspaceBotOperation::EndInternalSession {
                request_id,
                bot_id,
                bot_session_id,
            } => {
                self.plan_end_internal_session_held(request_id, bot_id, bot_session_id, now)
                    .await?
            }
            WorkspaceBotOperation::RaiseBotApproval {
                request_id,
                bot_id,
                bot_session_id,
                summary,
            } => {
                self.plan_raise_bot_approval_held(request_id, bot_id, bot_session_id, summary, now)
                    .await?
            }
            WorkspaceBotOperation::GetBot { .. }
            | WorkspaceBotOperation::ListBots { .. }
            | WorkspaceBotOperation::ListInternalSessions { .. }
            | WorkspaceBotOperation::ListBotApprovals { .. } => {
                return Err(corrupt("workspace_bot.read_in_write"));
            }
        };

        let (mut write_statements, result) = match planned {
            Ok((statements, answer)) => (statements, WorkspaceBotResult::Done { answer }),
            Err(refusal) => (vec![], WorkspaceBotResult::Refused { refusal }),
        };

        let mut statements = floor_guards;
        statements.extend(actor.statements);
        statements.append(&mut write_statements);
        statements.extend(fleet_request_log::retain_organization_request(
            &request_id,
            &actor.actor,
            &digest,
            &result,
            &now.to_rfc3339(),
            &cutoff,
        )?);

        match self
            .execution
            .statement_host()
            .run_batch(StatementBatch {
                statements,
                alarm: AlarmUpdate::Unchanged,
            })
            .await
        {
            Ok(BatchOutcome::Applied { .. }) => Ok(result),
            Ok(BatchOutcome::GuardFailed { .. } | BatchOutcome::ConstraintViolated { .. }) => {
                Ok(WorkspaceBotResult::Conflict {})
            }
            Ok(BatchOutcome::StatementRejected { .. }) => {
                Ok(WorkspaceBotResult::CentralUnavailable {})
            }
            Err(StoreFailure::AnswerLost) => Ok(WorkspaceBotResult::OutcomeUnknown {}),
            Err(StoreFailure::Unavailable) => Ok(WorkspaceBotResult::CentralUnavailable {}),
            Err(error) => Err(error),
        }
    }

    async fn plan_register_bot_held(
        &self,
        request_id: RequestId,
        caller: CollaborationCaller,
        home_workspaces: Vec<WorkspaceId>,
        display_name: ResourceName,
        harness_kind: BotHarnessSubmission,
        now: Timestamp,
    ) -> Result<
        Result<(Vec<GuardedStatement>, WorkspaceBotAnswer), WorkspaceBotRefusal>,
        StoreFailure,
    > {
        let validated =
            match validate_workspace_bot_registration(&caller, &home_workspaces, harness_kind) {
                Ok(validated) => validated,
                Err(refusal) => return Ok(Err(refusal)),
            };
        if !collab_store::workspace_exists(
            self.execution.statement_host(),
            &validated.home_workspace_id,
        )
        .await?
        {
            return Ok(Err(WorkspaceBotRefusal::WorkspaceNotFound {
                workspace_id: validated.home_workspace_id,
            }));
        }
        let bot_id: WorkspaceBotId = self.execution.mint()?;
        let view = build_registered_workspace_bot(bot_id, &validated, display_name, now);
        let statements = bot_store::plan_insert_workspace_bot(&view).to_vec();
        Ok(Ok((
            statements,
            WorkspaceBotAnswer::Registered {
                request_id,
                bot: Box::new(view),
            },
        )))
    }

    async fn plan_revoke_bot_held(
        &self,
        request_id: RequestId,
        caller: CollaborationCaller,
        bot_id: WorkspaceBotId,
        now: Timestamp,
    ) -> Result<
        Result<(Vec<GuardedStatement>, WorkspaceBotAnswer), WorkspaceBotRefusal>,
        StoreFailure,
    > {
        let Some(existing) =
            bot_store::read_workspace_bot_by_id(self.execution.statement_host(), &bot_id).await?
        else {
            return Ok(Err(WorkspaceBotRefusal::BotNotFound { bot_id }));
        };
        let previous_state = existing.state();
        let next = match apply_workspace_bot_revocation(&caller, &existing, now) {
            Ok(next) => next,
            Err(refusal) => return Ok(Err(refusal)),
        };
        let statement = bot_store::plan_revoke_workspace_bot(&next, previous_state)?;
        Ok(Ok((
            vec![statement],
            WorkspaceBotAnswer::Revoked {
                request_id,
                bot: Box::new(next),
            },
        )))
    }

    async fn plan_start_internal_session_held(
        &self,
        request_id: RequestId,
        bot_id: WorkspaceBotId,
        now: Timestamp,
    ) -> Result<
        Result<(Vec<GuardedStatement>, WorkspaceBotAnswer), WorkspaceBotRefusal>,
        StoreFailure,
    > {
        let Some(bot) =
            bot_store::read_workspace_bot_by_id(self.execution.statement_host(), &bot_id).await?
        else {
            return Ok(Err(WorkspaceBotRefusal::BotNotFound { bot_id }));
        };
        let bot_session_id: BotSessionId = self.execution.mint()?;
        let session = match start_workspace_bot_internal_session(&bot, bot_session_id, now) {
            Ok(session) => session,
            Err(refusal) => return Ok(Err(refusal)),
        };
        let statement = bot_store::plan_insert_bot_internal_session(&session);
        Ok(Ok((
            vec![statement],
            WorkspaceBotAnswer::InternalSessionStarted {
                request_id,
                session: Box::new(session),
            },
        )))
    }

    async fn plan_end_internal_session_held(
        &self,
        request_id: RequestId,
        bot_id: WorkspaceBotId,
        bot_session_id: BotSessionId,
        now: Timestamp,
    ) -> Result<
        Result<(Vec<GuardedStatement>, WorkspaceBotAnswer), WorkspaceBotRefusal>,
        StoreFailure,
    > {
        let host = self.execution.statement_host();
        if bot_store::read_workspace_bot_by_id(host, &bot_id)
            .await?
            .is_none()
        {
            return Ok(Err(WorkspaceBotRefusal::BotNotFound { bot_id }));
        }
        let Some(existing) =
            bot_store::read_bot_internal_session_by_id(host, &bot_session_id).await?
        else {
            return Ok(Err(WorkspaceBotRefusal::BotSessionNotFound {
                bot_session_id,
            }));
        };
        let previous_state = existing.state();
        let next = match end_workspace_bot_internal_session(&bot_id, &existing, now) {
            Ok(next) => next,
            Err(refusal) => return Ok(Err(refusal)),
        };
        let statement = bot_store::plan_end_bot_internal_session(&next, previous_state)?;
        Ok(Ok((
            vec![statement],
            WorkspaceBotAnswer::InternalSessionEnded {
                request_id,
                session: Box::new(next),
            },
        )))
    }

    async fn plan_raise_bot_approval_held(
        &self,
        request_id: RequestId,
        bot_id: WorkspaceBotId,
        bot_session_id: Option<BotSessionId>,
        summary: PostText,
        now: Timestamp,
    ) -> Result<
        Result<(Vec<GuardedStatement>, WorkspaceBotAnswer), WorkspaceBotRefusal>,
        StoreFailure,
    > {
        let host = self.execution.statement_host();
        let Some(bot) = bot_store::read_workspace_bot_by_id(host, &bot_id).await? else {
            return Ok(Err(WorkspaceBotRefusal::BotNotFound { bot_id }));
        };
        let internal_session = match bot_session_id {
            None => None,
            Some(session_id) => {
                let Some(session) =
                    bot_store::read_bot_internal_session_by_id(host, &session_id).await?
                else {
                    return Ok(Err(WorkspaceBotRefusal::BotSessionNotFound {
                        bot_session_id: session_id,
                    }));
                };
                Some(session)
            }
        };
        let approval_request_id: ApprovalRequestId = self.execution.mint()?;
        let approval = match build_workspace_bot_approval_provenance(
            &bot,
            internal_session.as_ref(),
            approval_request_id,
            summary,
            now,
        ) {
            Ok(view) => view,
            Err(refusal) => return Ok(Err(refusal)),
        };
        Ok(Ok((
            bot_store::plan_insert_bot_approval_request(&approval).to_vec(),
            WorkspaceBotAnswer::ApprovalRaised {
                request_id,
                approval: Box::new(approval),
            },
        )))
    }
}
