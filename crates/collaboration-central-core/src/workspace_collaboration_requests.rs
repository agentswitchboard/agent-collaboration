//! Held-turn command execution for bilateral workspace collaboration and O(1) shared-thread
//! invitations (`workspace-collaboration/DEL-01`, `R1`, `R2`, `D1`).
use crate::WorkspaceRuntime;
use crate::workspace_collaboration_store as store;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, Statement, StatementBatch, StoreFailure,
};
use fleet_runtime_ports::{
    CentralStore, WorkspaceStores,
    guarded_statements::text,
    stored_values::{json, string},
    workspace_decode_error::corrupt,
};
use workspace_ids::{PersonId, RequestId, ThreadId, WorkspaceCollaborationId, WorkspaceId};
use workspace_model::workspace_collaboration_wire::{
    CanonicalWorkspacePair, CollaborationCaller, SharedThreadCursor, SharedThreadInvitationView,
    SharedThreadInvitationViewParts, WorkspaceCollaborationAnswer, WorkspaceCollaborationCommand,
    WorkspaceCollaborationOperation, WorkspaceCollaborationRefusal, WorkspaceCollaborationResult,
    WorkspacePairError,
};
use workspace_model::{Identity, Timestamp};
use workspace_rules::workspace_collaboration_checkpoints::{
    BilateralCollaborationStatus, SharedThreadInvitationCheck, SharedThreadInvitationDecision,
    admit_shared_thread_invitation,
};
use workspace_rules::workspace_collaboration_machine::{
    BilateralProposalInput, WorkspaceCollaborationEvent, WorkspaceCollaborationMachine,
    propose_bilateral_collaboration,
};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// Execute one workspace-collaboration command under the organization's central turn.
    #[cfg(feature = "test-support")]
    pub async fn execute_workspace_collaboration(
        &self,
        command: WorkspaceCollaborationCommand,
    ) -> Result<WorkspaceCollaborationResult, StoreFailure> {
        let _turn = self.execution.take_central_turn().await;
        let now = self.execution.now()?;
        self.execute_workspace_collaboration_held(command, Vec::new(), now)
            .await
    }

    /// Execute one workspace-collaboration command while already holding the central turn,
    /// prepending optional person/organization floor guards to any atomic commit.
    pub(crate) async fn execute_workspace_collaboration_held(
        &self,
        command: WorkspaceCollaborationCommand,
        floor_guards: Vec<GuardedStatement>,
        now: Timestamp,
    ) -> Result<WorkspaceCollaborationResult, StoreFailure> {
        let person_id = match &command.caller {
            CollaborationCaller::Person { person_id } => person_id.clone(),
            CollaborationCaller::Session { .. } => {
                return Ok(WorkspaceCollaborationResult::Refused {
                    refusal: WorkspaceCollaborationRefusal::PersonCallerRequired {},
                });
            }
        };

        match &command.operation {
            WorkspaceCollaborationOperation::List {
                workspace_id,
                state,
                limit,
                after_collaboration_id,
            } => {
                let mut collaborations = store::list_collaborations_for_workspace(
                    self.execution.statement_host(),
                    workspace_id,
                    *state,
                    after_collaboration_id.as_ref(),
                    limit.get().saturating_add(1),
                )
                .await?;
                let has_more = collaborations.len() > usize::from(limit.get());
                if has_more {
                    collaborations.truncate(usize::from(limit.get()));
                }
                let next_after_collaboration_id = has_more
                    .then(|| {
                        collaborations
                            .last()
                            .map(|item| item.collaboration_id().clone())
                    })
                    .flatten();
                Ok(WorkspaceCollaborationResult::Done {
                    answer: WorkspaceCollaborationAnswer::Listed {
                        limit: *limit,
                        after_collaboration_id: after_collaboration_id.clone(),
                        collaborations,
                        next_after_collaboration_id,
                    },
                })
            }
            WorkspaceCollaborationOperation::ListSharedThreads {
                workspace_id,
                peer_workspace_id,
                limit,
                after,
            } => {
                let fetch_limit = limit.get().saturating_add(1);
                let mut invitations = store::list_shared_threads_by_invited(
                    self.execution.statement_host(),
                    workspace_id,
                    peer_workspace_id.as_ref(),
                    after.as_ref(),
                    fetch_limit,
                )
                .await?;
                let hosted = store::list_shared_threads_by_host(
                    self.execution.statement_host(),
                    workspace_id,
                    peer_workspace_id.as_ref(),
                    after.as_ref(),
                    fetch_limit,
                )
                .await?;
                invitations.extend(hosted);
                invitations.sort_by(|left, right| {
                    left.thread_id()
                        .cmp(right.thread_id())
                        .then_with(|| left.host_workspace_id().cmp(right.host_workspace_id()))
                        .then_with(|| {
                            left.invited_workspace_id()
                                .cmp(right.invited_workspace_id())
                        })
                });
                let has_more = invitations.len() > usize::from(limit.get());
                if has_more {
                    invitations.truncate(usize::from(limit.get()));
                }
                let next_after = has_more
                    .then(|| {
                        invitations.last().map(|item| SharedThreadCursor {
                            thread_id: item.thread_id().clone(),
                            host_workspace_id: item.host_workspace_id().clone(),
                            invited_workspace_id: item.invited_workspace_id().clone(),
                        })
                    })
                    .flatten();
                Ok(WorkspaceCollaborationResult::Done {
                    answer: WorkspaceCollaborationAnswer::SharedThreadsListed {
                        limit: *limit,
                        after: after.clone(),
                        invitations,
                        next_after,
                    },
                })
            }
            WorkspaceCollaborationOperation::Propose { request_id, .. }
            | WorkspaceCollaborationOperation::Accept { request_id, .. }
            | WorkspaceCollaborationOperation::Revoke { request_id, .. }
            | WorkspaceCollaborationOperation::InviteWorkspaceToThread { request_id, .. }
            | WorkspaceCollaborationOperation::RevokeSharedThreadInvitation {
                request_id, ..
            } => {
                let request_id = request_id.clone();
                self.execute_workspace_collaboration_write_held(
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

    async fn execute_workspace_collaboration_write_held(
        &self,
        person_id: PersonId,
        request_id: RequestId,
        caller: CollaborationCaller,
        operation: WorkspaceCollaborationOperation,
        floor_guards: Vec<GuardedStatement>,
        now: Timestamp,
    ) -> Result<WorkspaceCollaborationResult, StoreFailure> {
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
                return Ok(WorkspaceCollaborationResult::Refused {
                    refusal: WorkspaceCollaborationRefusal::RequestIdReused {},
                });
            }
            let answer: WorkspaceCollaborationResult = json(
                string(&existing_rows, row, "answer")?,
                "runtime_request_log.answer",
            )?;
            if matches!(
                answer,
                WorkspaceCollaborationResult::Conflict {}
                    | WorkspaceCollaborationResult::OutcomeUnknown {}
                    | WorkspaceCollaborationResult::CentralUnavailable {}
            ) {
                return Err(corrupt("runtime_request_log.answer"));
            }
            return Ok(answer);
        }

        let actor = self.plan_verified_person_actor(&person_id, now).await?;
        let planned = match operation {
            WorkspaceCollaborationOperation::Propose {
                request_id,
                proposing_workspace_id,
                peer_workspace_id,
            } => {
                self.plan_propose_held(
                    request_id,
                    caller,
                    proposing_workspace_id,
                    peer_workspace_id,
                    now,
                )
                .await?
            }
            WorkspaceCollaborationOperation::Accept {
                request_id,
                collaboration_id,
                accepting_workspace_id,
            } => {
                self.plan_accept_held(
                    request_id,
                    caller,
                    collaboration_id,
                    accepting_workspace_id,
                    now,
                )
                .await?
            }
            WorkspaceCollaborationOperation::Revoke {
                request_id,
                collaboration_id,
                revoking_workspace_id,
            } => {
                self.plan_revoke_held(
                    request_id,
                    caller,
                    collaboration_id,
                    revoking_workspace_id,
                    now,
                )
                .await?
            }
            WorkspaceCollaborationOperation::InviteWorkspaceToThread {
                request_id,
                host_workspace_id,
                thread_id,
                invited_workspace_id,
            } => {
                match self
                    .plan_invite_shared_thread_held(
                        request_id,
                        caller,
                        host_workspace_id,
                        thread_id,
                        invited_workspace_id,
                        now,
                    )
                    .await
                {
                    Ok(planned) => planned,
                    Err(StoreFailure::Unavailable | StoreFailure::AnswerLost) => {
                        return Ok(WorkspaceCollaborationResult::CentralUnavailable {});
                    }
                    Err(error) => return Err(error),
                }
            }
            WorkspaceCollaborationOperation::RevokeSharedThreadInvitation {
                request_id,
                host_workspace_id,
                thread_id,
                invited_workspace_id,
            } => {
                self.plan_revoke_shared_thread_held(
                    request_id,
                    host_workspace_id,
                    thread_id,
                    invited_workspace_id,
                )
                .await?
            }
            WorkspaceCollaborationOperation::List { .. }
            | WorkspaceCollaborationOperation::ListSharedThreads { .. } => {
                return Err(corrupt("workspace_collaboration.read_in_write"));
            }
        };

        let (mut write_statements, result) = match planned {
            Ok((statements, answer)) => (statements, WorkspaceCollaborationResult::Done { answer }),
            Err(refusal) => (vec![], WorkspaceCollaborationResult::Refused { refusal }),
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
                Ok(WorkspaceCollaborationResult::Conflict {})
            }
            Ok(BatchOutcome::StatementRejected { .. }) => {
                Ok(WorkspaceCollaborationResult::CentralUnavailable {})
            }
            Err(StoreFailure::AnswerLost) => Ok(WorkspaceCollaborationResult::OutcomeUnknown {}),
            Err(StoreFailure::Unavailable) => {
                Ok(WorkspaceCollaborationResult::CentralUnavailable {})
            }
            Err(error) => Err(error),
        }
    }

    async fn plan_propose_held(
        &self,
        request_id: RequestId,
        caller: CollaborationCaller,
        proposing_workspace_id: WorkspaceId,
        peer_workspace_id: WorkspaceId,
        now: Timestamp,
    ) -> Result<
        Result<
            (Vec<GuardedStatement>, WorkspaceCollaborationAnswer),
            WorkspaceCollaborationRefusal,
        >,
        StoreFailure,
    > {
        let pair = match CanonicalWorkspacePair::new(
            proposing_workspace_id.clone(),
            peer_workspace_id.clone(),
        ) {
            Ok(pair) => pair,
            Err(WorkspacePairError::SameWorkspace | WorkspacePairError::NonCanonicalOrder) => {
                return Ok(Err(
                    WorkspaceCollaborationRefusal::SameWorkspaceNotAllowed {
                        workspace_id: proposing_workspace_id,
                    },
                ));
            }
        };
        let host = self.execution.statement_host();
        if !store::workspace_exists(host, &proposing_workspace_id).await? {
            return Ok(Err(WorkspaceCollaborationRefusal::WorkspaceNotFound {
                workspace_id: proposing_workspace_id,
            }));
        }
        if !store::workspace_exists(host, &peer_workspace_id).await? {
            return Ok(Err(WorkspaceCollaborationRefusal::WorkspaceNotFound {
                workspace_id: peer_workspace_id,
            }));
        }
        let existing = store::read_collaboration_by_pair(host, &pair).await?;
        let collaboration_id: WorkspaceCollaborationId = self.execution.mint()?;
        let input = BilateralProposalInput {
            collaboration_id,
            caller,
            proposing_workspace_id,
            peer_workspace_id,
            at: now,
        };
        match propose_bilateral_collaboration(existing.iter(), input) {
            Ok((record, _effect)) => {
                let statement = store::plan_insert_collaboration(&record);
                Ok(Ok((
                    vec![statement],
                    WorkspaceCollaborationAnswer::Proposed {
                        request_id,
                        collaboration: Box::new(record.to_view()),
                    },
                )))
            }
            Err(refusal) => Ok(Err(refusal)),
        }
    }

    async fn plan_accept_held(
        &self,
        request_id: RequestId,
        caller: CollaborationCaller,
        collaboration_id: WorkspaceCollaborationId,
        accepting_workspace_id: WorkspaceId,
        now: Timestamp,
    ) -> Result<
        Result<
            (Vec<GuardedStatement>, WorkspaceCollaborationAnswer),
            WorkspaceCollaborationRefusal,
        >,
        StoreFailure,
    > {
        let Some(existing) =
            store::read_collaboration_by_id(self.execution.statement_host(), &collaboration_id)
                .await?
        else {
            return Ok(Err(WorkspaceCollaborationRefusal::CollaborationNotFound {
                collaboration_id,
            }));
        };
        let previous_state = existing.state();
        match WorkspaceCollaborationMachine::apply(
            &existing,
            WorkspaceCollaborationEvent::Accept {
                caller,
                accepting_workspace_id,
                at: now,
            },
        ) {
            Ok((next, _effects)) => {
                let statement = store::plan_update_collaboration_transition(&next, previous_state);
                Ok(Ok((
                    vec![statement],
                    WorkspaceCollaborationAnswer::Accepted {
                        request_id,
                        collaboration: Box::new(next.to_view()),
                    },
                )))
            }
            Err(refusal) => Ok(Err(refusal.into())),
        }
    }

    async fn plan_revoke_held(
        &self,
        request_id: RequestId,
        caller: CollaborationCaller,
        collaboration_id: WorkspaceCollaborationId,
        revoking_workspace_id: WorkspaceId,
        now: Timestamp,
    ) -> Result<
        Result<
            (Vec<GuardedStatement>, WorkspaceCollaborationAnswer),
            WorkspaceCollaborationRefusal,
        >,
        StoreFailure,
    > {
        let Some(existing) =
            store::read_collaboration_by_id(self.execution.statement_host(), &collaboration_id)
                .await?
        else {
            return Ok(Err(WorkspaceCollaborationRefusal::CollaborationNotFound {
                collaboration_id,
            }));
        };
        let previous_state = existing.state();
        match WorkspaceCollaborationMachine::apply(
            &existing,
            WorkspaceCollaborationEvent::Revoke {
                caller,
                revoking_workspace_id,
                at: now,
            },
        ) {
            Ok((next, _effects)) => {
                let statement = store::plan_update_collaboration_transition(&next, previous_state);
                Ok(Ok((
                    vec![statement],
                    WorkspaceCollaborationAnswer::Revoked {
                        request_id,
                        collaboration: Box::new(next.to_view()),
                    },
                )))
            }
            Err(refusal) => Ok(Err(refusal.into())),
        }
    }

    async fn plan_invite_shared_thread_held(
        &self,
        request_id: RequestId,
        caller: CollaborationCaller,
        host_workspace_id: WorkspaceId,
        thread_id: ThreadId,
        invited_workspace_id: WorkspaceId,
        now: Timestamp,
    ) -> Result<
        Result<
            (Vec<GuardedStatement>, WorkspaceCollaborationAnswer),
            WorkspaceCollaborationRefusal,
        >,
        StoreFailure,
    > {
        let pair = match CanonicalWorkspacePair::new(
            host_workspace_id.clone(),
            invited_workspace_id.clone(),
        ) {
            Ok(pair) => pair,
            Err(WorkspacePairError::SameWorkspace | WorkspacePairError::NonCanonicalOrder) => {
                return Ok(Err(
                    WorkspaceCollaborationRefusal::SameWorkspaceNotAllowed {
                        workspace_id: host_workspace_id,
                    },
                ));
            }
        };
        let host = self.execution.statement_host();
        if !store::workspace_exists(host, &host_workspace_id).await? {
            return Ok(Err(WorkspaceCollaborationRefusal::WorkspaceNotFound {
                workspace_id: host_workspace_id,
            }));
        }
        if !store::workspace_exists(host, &invited_workspace_id).await? {
            return Ok(Err(WorkspaceCollaborationRefusal::WorkspaceNotFound {
                workspace_id: invited_workspace_id,
            }));
        }

        let thread_rows = self
            .execution
            .read_workspace(
                &host_workspace_id,
                Statement {
                    sql: "SELECT thread_id FROM workspace_threads WHERE thread_id = ?1",
                    args: vec![text(&thread_id)],
                },
            )
            .await?;
        let thread_workspace_id = if thread_rows.rows.is_empty() {
            invited_workspace_id.clone()
        } else {
            host_workspace_id.clone()
        };

        let existing_collab = store::read_collaboration_by_pair(host, &pair).await?;
        let bilateral_state =
            BilateralCollaborationStatus::from_option(existing_collab.as_ref().map(|c| c.state()));
        let already_invited = store::verify_shared_thread_invitation_for_collaboration(
            host,
            &host_workspace_id,
            &thread_id,
            &invited_workspace_id,
            existing_collab.as_ref().map(|c| c.collaboration_id()),
        )
        .await?;

        let decision = admit_shared_thread_invitation(&SharedThreadInvitationCheck {
            caller,
            host_workspace_id: host_workspace_id.clone(),
            thread_workspace_id,
            thread_id: thread_id.clone(),
            invited_workspace_id: invited_workspace_id.clone(),
            bilateral_state,
            already_invited,
        });
        match decision {
            SharedThreadInvitationDecision::Refused(refusal) => Ok(Err(refusal)),
            SharedThreadInvitationDecision::Admitted {
                invited_by_person_id,
            } => {
                let collaboration_id = existing_collab
                    .as_ref()
                    .map(|c| c.collaboration_id().clone())
                    .ok_or_else(|| corrupt("workspace_collaborations.active_missing"))?;
                let invitation =
                    SharedThreadInvitationView::try_from(SharedThreadInvitationViewParts {
                        host_workspace_id,
                        thread_id,
                        invited_workspace_id,
                        collaboration_id,
                        invited_by_person_id,
                        invited_at: now,
                    })
                    .map_err(|_| corrupt("workspace_shared_threads.invariants"))?;
                let statement = store::plan_insert_shared_thread(&invitation, now);
                Ok(Ok((
                    vec![statement],
                    WorkspaceCollaborationAnswer::SharedThreadInvited {
                        request_id,
                        invitation,
                    },
                )))
            }
        }
    }

    async fn plan_revoke_shared_thread_held(
        &self,
        request_id: RequestId,
        host_workspace_id: WorkspaceId,
        thread_id: ThreadId,
        invited_workspace_id: WorkspaceId,
    ) -> Result<
        Result<
            (Vec<GuardedStatement>, WorkspaceCollaborationAnswer),
            WorkspaceCollaborationRefusal,
        >,
        StoreFailure,
    > {
        if host_workspace_id == invited_workspace_id {
            return Ok(Err(
                WorkspaceCollaborationRefusal::SameWorkspaceNotAllowed {
                    workspace_id: host_workspace_id,
                },
            ));
        }
        let exists = store::read_shared_thread_invitation_collaboration_id(
            self.execution.statement_host(),
            &host_workspace_id,
            &thread_id,
            &invited_workspace_id,
        )
        .await?
        .is_some();
        if !exists {
            return Ok(Err(
                WorkspaceCollaborationRefusal::SharedThreadInvitationNotFound {
                    thread_id,
                    invited_workspace_id,
                },
            ));
        }
        let statement =
            store::plan_delete_shared_thread(&host_workspace_id, &thread_id, &invited_workspace_id);
        Ok(Ok((
            vec![statement],
            WorkspaceCollaborationAnswer::SharedThreadInvitationRevoked {
                request_id,
                host_workspace_id,
                thread_id,
                invited_workspace_id,
            },
        )))
    }
}
