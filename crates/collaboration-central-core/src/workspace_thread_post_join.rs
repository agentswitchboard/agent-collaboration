//! A session that posts to an open thread joins it as a participant in the same step.
//!
//! The person link does the same for a person's post (`person_link_admission/board_post.rs`).

use crate::workspace_rule_dispatch::ResolvedOperation;
use crate::workspace_rule_inputs::thread_reads;
use central_storage::StoreFailure;
use fleet_runtime::FleetRuntime;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_workspace_access::workspace_row_codec::WorkspaceRows;
use workspace_model as m;
use workspace_rules as rules;

/// The membership a post needs and its poster does not have yet.
pub(crate) struct ThreadPostJoin {
    /// The join is its own workspace change, ahead of the post's.
    change_id: m::ChangeId,
    member: m::ThreadMember,
}

impl ThreadPostJoin {
    /// `None` unless a session posts to a thread it is not a participant of.
    /// This only names the join: [`Self::plan`] decides whether it happens.
    pub(crate) fn needed_by<Host: CentralStore, Stores: WorkspaceStores>(
        execution: &FleetRuntime<Host, Stores>,
        context: &rules::WriteContext,
        resolved: &ResolvedOperation,
        rows: &WorkspaceRows,
    ) -> Result<Option<Self>, StoreFailure> {
        let m::WorkspaceCommand::Thread(m::ThreadCommand::ThreadPost { thread_id, .. }) =
            &resolved.command
        else {
            return Ok(None);
        };
        if context.caller != rules::CallerKind::Session {
            return Ok(None);
        }
        let current = rows.members.iter().find(|member| {
            member.thread_id == *thread_id
                && member.actor_identity_id == context.actor
                && member.state == m::MembershipState::Joined
        });
        // Joining as a participant also lifts an observer, who keeps the same member id.
        let thread_member_id = match current {
            Some(member) if member.role == m::MemberRole::Participant => return Ok(None),
            Some(observer) => observer.thread_member_id.clone(),
            None => execution.mint()?,
        };
        Ok(Some(Self {
            change_id: execution.mint()?,
            member: m::ThreadMember {
                thread_member_id,
                thread_id: thread_id.clone(),
                actor_identity_id: context.actor.clone(),
                role: m::MemberRole::Participant,
                notifications: m::NotificationSetting::On,
                state: m::MembershipState::Joined,
            },
        }))
    }

    /// How many workspace changes the plan commits: the join, then the post.
    pub(crate) const CHANGES: u64 = 2;

    /// The post is decided first, as the participant its author would be. A post
    /// refused for any reason leaves no statement behind, so nobody joins by failing.
    pub(crate) fn plan(
        &self,
        context: &rules::WriteContext,
        resolved: &ResolvedOperation,
        rows: &WorkspaceRows,
    ) -> Result<rules::RulePlan, m::RefusalReason> {
        let m::WorkspaceCommand::Thread(post_command) = &resolved.command else {
            return Err(m::RefusalReason::InvalidInput {
                field: "threadPost".to_owned(),
            });
        };
        let post = rules::change_thread(
            context,
            post_command,
            rules::ThreadReads {
                caller_member: Some(&self.member),
                ..thread_reads(context, post_command, resolved, rows)
            },
        )?;
        let join_command = m::ThreadCommand::JoinThread {
            thread_id: self.member.thread_id.clone(),
            member_id: self.member.thread_member_id.clone(),
            role: m::MemberRole::Participant,
        };
        let mut plan = rules::change_thread(
            &rules::WriteContext {
                workspace_id: context.workspace_id.clone(),
                actor: context.actor.clone(),
                caller: context.caller,
                change_id: self.change_id.clone(),
                now: context.now,
            },
            &join_command,
            thread_reads(context, &join_command, resolved, rows),
        )?;
        plan.batch.statements.extend(post.batch.statements);
        plan.answer = post.answer;
        Ok(plan)
    }
}
