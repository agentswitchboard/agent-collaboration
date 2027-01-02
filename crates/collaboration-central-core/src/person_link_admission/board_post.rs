//! A signed-in person posts on a Board thread (`workspaces-boards-and-nudge/DEL-BN-1`).
//!
//! The workspace turn is taken before the central turn, like every workspace
//! write. A member who may use the Board need not join first: when they are not
//! yet a participant, their join and their post are one workspace batch, so the
//! post is authored by their person actor and wakes its addressees through the
//! ordinary notice drain. The answer shares the workspace request log with
//! session writes, so a retry with the same `operationId` replays it.
use super::PersonLinkReply;
use super::board_calls::board_not_permitted;
use super::replies::committed_write_reply;
use crate::WorkspaceRuntime;
use crate::workspace_governance_store::workspace_access::holds_workspace_permission;
use central_link_protocol::{
    CorrelationId,
    person_link_rpc::{
        PersonBoardRefusalReason, PersonPostToThreadReply, PostToThread, PostToThreadRpc,
    },
};
use central_person_link::PersonSocketAttachment;
use central_storage::{AlarmUpdate, BatchOutcome, StatementBatch, StoreFailure};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use fleet_runtime_ports::{CentralStore, WorkspaceStores, workspace_decode_error::corrupt};
use fleet_signin::{
    FleetPermission,
    authorization_floor_store::{organization_guard, person_guard},
};
use fleet_workspace_access::workspace_row_codec::WorkspaceRows;
use workspace_model::{
    self as m, Addressee, ItemRef, MemberRole, MembershipState, RefusalReason, ThreadCommand,
    ThreadState, workspace_membership::WorkspacePermission,
};

/// The answer one admitted post leaves in the workspace request log.
fn posted(post: &m::PostId, position: m::ChangePosition) -> m::WorkspaceResult {
    m::WorkspaceResult::Done(m::WorkspaceAnswer::Created {
        item: ItemRef::Post(post.clone()),
        position,
    })
}

/// A retained answer as the person sees it.
fn replayed(answer: m::WorkspaceResult) -> Result<PersonPostToThreadReply, StoreFailure> {
    match answer {
        m::WorkspaceResult::Done(m::WorkspaceAnswer::Created {
            item: ItemRef::Post(post_id),
            ..
        }) => Ok(PersonPostToThreadReply::Posted { post_id }),
        m::WorkspaceResult::Refused(reason) => {
            refusal(reason).map(|reason| PersonPostToThreadReply::Refused { reason })
        }
        // Another write kept this request id: a session's write in the same
        // log, which the person may not replay.
        _ => Ok(PersonPostToThreadReply::Refused {
            reason: PersonBoardRefusalReason::RequestIdReused {},
        }),
    }
}

/// The Board refusal for a thread rule's refusal. A post's own rule never
/// answers membership refusals here, because the person joins first.
fn refusal(reason: RefusalReason) -> Result<PersonBoardRefusalReason, StoreFailure> {
    match reason {
        RefusalReason::RequestIdReused => Ok(PersonBoardRefusalReason::RequestIdReused {}),
        RefusalReason::NotFound { .. } => Ok(PersonBoardRefusalReason::ThreadNotFound {}),
        RefusalReason::ThreadResolved { .. } => Ok(PersonBoardRefusalReason::ThreadArchived {}),
        RefusalReason::UnheldAddressee | RefusalReason::UnknownActor { .. } => {
            Ok(PersonBoardRefusalReason::InvalidAddressee {})
        }
        _ => Err(corrupt("person board post refusal")),
    }
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(super) async fn handle_person_post_to_thread(
        &self,
        completed: &mut crate::person_event::PersonEvent,
        connection: &PersonSocketAttachment,
        correlation: CorrelationId,
        request: Envelope<OrganizationId, PostToThread>,
    ) -> Result<PersonLinkReply, StoreFailure> {
        let workspace = request.body.workspace_id.clone();
        let workspace_turn = self
            .execution
            .workspace_turns()
            .take(&workspace)
            .await
            .before_reply(&completed.turns);
        let central_turn = self
            .execution
            .take_central_turn()
            .await
            .before_reply(&completed.turns);
        let Some((organization, person, now)) = self.board_link_standing(connection).await? else {
            return Ok(PersonLinkReply::Reconnect);
        };
        let organization_id = connection.organization().as_str();
        if !connection.permits(FleetPermission::ViewOrganization)
            || !holds_workspace_permission(
                self.execution.statement_host(),
                organization_id,
                &workspace,
                connection.person(),
                WorkspacePermission::UseBoard,
            )
            .await?
        {
            return committed_write_reply::<PostToThreadRpc>(
                correlation,
                request.target,
                Ok(board_not_permitted()),
            );
        }
        let floor_guards = vec![
            organization_guard(organization_id, &organization)?,
            person_guard(organization_id, connection.person().as_str(), &person)?,
        ];
        let answer = self
            .post_to_thread_held(connection.person(), request.body, floor_guards, now)
            .await;
        drop(central_turn);
        // Preserve workspace_turn -> central_turn when the drain takes the central turn again.
        let committed = matches!(answer, Ok(PersonPostToThreadReply::Posted { .. }));
        let answer = match answer {
            Ok(reply) if committed => match self.drain_after_request(&workspace).await {
                Ok(()) => Ok(reply),
                // The post committed; a retry with the same operation reads it.
                Err(StoreFailure::Unavailable | StoreFailure::AnswerLost) => {
                    Err(StoreFailure::AnswerLost)
                }
                Err(error) => Err(error),
            },
            answer => answer,
        };
        drop(workspace_turn);
        completed.committed = true;
        committed_write_reply::<PostToThreadRpc>(correlation, request.target, answer)
    }

    /// The caller holds the workspace turn, then the central turn, and has
    /// admitted the person's `useBoard` in the workspace.
    async fn post_to_thread_held(
        &self,
        person: &workspace_ids::PersonId,
        request: PostToThread,
        floor_guards: Vec<central_storage::GuardedStatement>,
        now: m::Timestamp,
    ) -> Result<PersonPostToThreadReply, StoreFailure> {
        let has_addressees = !request.addressees.is_empty();
        let workspace = &request.workspace_id;
        let addressees: Vec<Addressee> = request
            .addressees
            .iter()
            .map(|actor_identity_id| Addressee::Actor {
                actor_identity_id: actor_identity_id.clone(),
            })
            .collect();
        let operation = m::WorkspaceOperation::ThreadPost {
            thread_id: request.thread_id.clone(),
            body: request.body.clone(),
            addressees: addressees.clone(),
        };
        let digest = fleet_runtime::workspace_request_log::digest(&operation)?;
        let cutoff = (now - chrono::Duration::hours(24)).to_rfc3339();
        if self
            .owner_decision_for_workspace_request(workspace, &request.operation_id)
            .await?
            .is_some()
        {
            return Ok(PersonPostToThreadReply::Refused {
                reason: PersonBoardRefusalReason::RequestIdReused {},
            });
        }
        let actor = self.plan_verified_person_actor(person, now).await?;
        let logged = self
            .execution
            .read_workspace(
                workspace,
                fleet_runtime::workspace_request_log::lookup_workspace_request(
                    &request.operation_id,
                    &cutoff,
                ),
            )
            .await?;
        if let Some(answer) =
            fleet_runtime::workspace_request_log::replay(&logged, &actor.actor, &digest)?
        {
            return replayed(answer);
        }
        for actor_identity_id in &request.addressees {
            if !self.access().named_actor(actor_identity_id).await? {
                return Ok(PersonPostToThreadReply::Refused {
                    reason: PersonBoardRefusalReason::InvalidAddressee {},
                });
            }
        }
        let rows = WorkspaceRows::decode(
            self.execution
                .read_workspace(
                    workspace,
                    crate::workspace_read_queries::read_statement(
                        workspace,
                        &actor.actor,
                        &operation,
                    )?,
                )
                .await?,
        )?;
        let thread = rows
            .threads
            .iter()
            .find(|thread| thread.thread_id == request.thread_id);
        match thread.map(|thread| thread.state) {
            None => {
                return Ok(PersonPostToThreadReply::Refused {
                    reason: PersonBoardRefusalReason::ThreadNotFound {},
                });
            }
            Some(ThreadState::Resolved) => {
                return Ok(PersonPostToThreadReply::Refused {
                    reason: PersonBoardRefusalReason::ThreadArchived {},
                });
            }
            Some(ThreadState::Open) => {}
        }
        let current = rows.members.iter().find(|member| {
            member.thread_id == request.thread_id
                && member.actor_identity_id == actor.actor
                && member.state == MembershipState::Joined
        });
        let context = |change_id| workspace_rules::WriteContext {
            workspace_id: workspace.clone(),
            actor: actor.actor.clone(),
            caller: workspace_rules::CallerKind::Person,
            change_id,
            now,
        };
        let post_addressee_ids = addressees
            .iter()
            .map(|_| self.execution.mint())
            .collect::<Result<Vec<_>, _>>()?;
        let reads = |caller_member| workspace_rules::ThreadReads {
            creator_missing: false,
            can_manage_workspace: false,
            post_addressee_ids: &post_addressee_ids,
            area: None,
            thread,
            caller_member,
            target_member: None,
            project_roles: &rows.project_roles,
            deliverable_roles: &rows.deliverable_roles,
        };
        let mut statements = Vec::new();
        let mut changes = 0_u64;
        // Joining as a participant also lifts an observer, so the post's own
        // rule always sees a participant.
        let joined;
        let member = if current.is_some_and(|member| member.role == MemberRole::Participant) {
            current
        } else {
            let member_id: m::ThreadMemberId = current.map_or_else(
                || self.execution.mint(),
                |member| Ok(member.thread_member_id.clone()),
            )?;
            let join = workspace_rules::change_thread(
                &context(self.execution.mint()?),
                &ThreadCommand::JoinThread {
                    thread_id: request.thread_id.clone(),
                    member_id: member_id.clone(),
                    role: MemberRole::Participant,
                },
                reads(current),
            );
            match join {
                Ok(plan) => statements.extend(plan.batch.statements),
                Err(reason) => {
                    return Ok(PersonPostToThreadReply::Refused {
                        reason: refusal(reason)?,
                    });
                }
            }
            changes += 1;
            joined = m::ThreadMember {
                thread_member_id: member_id,
                thread_id: request.thread_id.clone(),
                actor_identity_id: actor.actor.clone(),
                role: MemberRole::Participant,
                notifications: m::NotificationSetting::On,
                state: MembershipState::Joined,
            };
            Some(&joined)
        };
        let post_id: m::PostId = self.execution.mint()?;
        let post = workspace_rules::change_thread(
            &context(self.execution.mint()?),
            &ThreadCommand::ThreadPost {
                post_id: post_id.clone(),
                thread_id: request.thread_id.clone(),
                body: request.body,
                addressees,
            },
            reads(member),
        );
        match post {
            Ok(plan) => statements.extend(plan.batch.statements),
            Err(reason) => {
                return Ok(PersonPostToThreadReply::Refused {
                    reason: refusal(reason)?,
                });
            }
        }
        changes += 1;
        let position = m::ChangePosition::try_from(rows.high_water.get() + changes)
            .map_err(|_| corrupt("position"))?;
        let answer = posted(&post_id, position);
        statements.extend(
            fleet_runtime::workspace_request_log::retain_workspace_request(
                &request.operation_id,
                &actor.actor,
                &digest,
                &answer,
                &now.to_rfc3339(),
                &cutoff,
            )?,
        );
        if !actor.statements.is_empty() {
            crate::central_statement_values::applied(
                self.execution
                    .statement_host()
                    .run_batch(StatementBatch {
                        statements: floor_guards.into_iter().chain(actor.statements).collect(),
                        alarm: AlarmUpdate::Unchanged,
                    })
                    .await?,
            )?;
        }
        self.preset_workspace_drain_held(workspace, now, None)
            .await?;
        let mark_committed = || {
            self.live_changes
                .mark_committed(central_link_protocol::LiveTopic::Boards);
            if has_addressees {
                self.live_changes
                    .mark_committed(central_link_protocol::LiveTopic::Inbox);
            }
        };
        match self
            .execution
            .batch_workspace(
                workspace,
                StatementBatch {
                    statements,
                    alarm: AlarmUpdate::Unchanged,
                },
            )
            .await
        {
            Ok(BatchOutcome::Applied { .. }) => mark_committed(),
            Err(StoreFailure::AnswerLost) => {
                mark_committed();
                return Err(StoreFailure::AnswerLost);
            }
            Ok(
                BatchOutcome::GuardFailed { .. }
                | BatchOutcome::ConstraintViolated { .. }
                | BatchOutcome::StatementRejected { .. },
            ) => return Err(StoreFailure::Unavailable),
            Err(error) => return Err(error),
        }
        #[cfg(feature = "test-support")]
        if self.execution.take_lost_reply(&request.operation_id) {
            return Err(StoreFailure::AnswerLost);
        }
        Ok(PersonPostToThreadReply::Posted { post_id })
    }
}
