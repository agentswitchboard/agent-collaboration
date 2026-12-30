use crate::organization_rules::require_area;
use crate::role_rules::{deliverable_role_name, project_role_name};
use crate::statement_plans::{
    RulePlan, WriteContext, change_metadata, change_row, exact, not_found, plan, text, unchanged,
};
use central_storage::{AlarmUpdate, GuardedStatement, StatementBatch};
use std::collections::BTreeSet;
use workspace_model::{
    Addressee, Area, AssignmentState, DeliverableRoleAssignment, ItemRef, MemberRole,
    MembershipState, NotificationSetting, PostAddresseeId, ProjectRoleAssignment, RefusalReason,
    RuleAnswer, Thread, ThreadCommand, ThreadId, ThreadMember, ThreadPostDraft, ThreadState,
    encode_json,
};

/// Role rows are needed only to validate role addressees, not to select recipients.
#[derive(Default)]
pub struct ThreadReads<'a> {
    pub post_addressee_ids: &'a [PostAddresseeId],
    pub area: Option<&'a Area>,
    pub thread: Option<&'a Thread>,
    pub caller_member: Option<&'a ThreadMember>,
    /// Central establishes these from live identity and membership reads.
    pub creator_missing: bool,
    pub can_manage_workspace: bool,
    pub target_member: Option<&'a ThreadMember>,
    pub project_roles: &'a [ProjectRoleAssignment],
    pub deliverable_roles: &'a [DeliverableRoleAssignment],
}
pub fn change_thread(
    context: &WriteContext,
    command: &ThreadCommand,
    reads: ThreadReads<'_>,
) -> Result<RulePlan, RefusalReason> {
    let now = || text(context.now.to_rfc3339());
    if let ThreadCommand::CreateThread {
        thread_id,
        member_id,
        area_id,
        title,
        first_post,
    } = command
    {
        require_area(context, area_id, reads.area)?;
        require_held_addressees(&first_post.addressees, &reads)?;
        let item = ItemRef::Thread(thread_id.clone());
        let mut statements = vec![
            exact(
                "INSERT INTO workspace_threads (thread_id,area_id,title,creator,state,created_at,updated_at,last_activity_at_ms,post_count,last_post_at,last_post_preview,created_position) VALUES (?,?,?,?,'open',?,?,?,0,NULL,NULL,(SELECT COALESCE(MAX(position),0)+1 FROM workspace_changes))",
                vec![
                    text(thread_id),
                    text(area_id),
                    text(title.as_str()),
                    text(&context.actor),
                    now(),
                    now(),
                    activity_millis(context)?,
                ],
            ),
            exact(
                "INSERT INTO workspace_thread_members (thread_member_id,thread_id,actor_identity_id,member_role,notifications,left_at,created_at,updated_at,created_position) VALUES (?,?,?,'participant',1,NULL,?,?,(SELECT COALESCE(MAX(created_position),0)+1 FROM workspace_thread_members))",
                vec![
                    text(member_id),
                    text(thread_id),
                    text(&context.actor),
                    now(),
                    now(),
                ],
            ),
            change_row(context, &context.change_id, "created", &item),
        ];
        statements.extend(post_statements(
            context,
            thread_id,
            first_post,
            reads.post_addressee_ids,
        )?);
        return Ok(RulePlan {
            batch: StatementBatch {
                statements,
                alarm: AlarmUpdate::Unchanged,
            },
            answer: RuleAnswer::Created { item },
        });
    }
    let thread_id = match command {
        ThreadCommand::CreateThread { thread_id, .. }
        | ThreadCommand::JoinThread { thread_id, .. }
        | ThreadCommand::AddThreadMember { thread_id, .. }
        | ThreadCommand::LeaveThread { thread_id }
        | ThreadCommand::SetNotifications { thread_id, .. }
        | ThreadCommand::ThreadPost { thread_id, .. }
        | ThreadCommand::ReopenThread { thread_id }
        | ThreadCommand::ResolveThread { thread_id, .. } => thread_id,
    };
    let thread = reads
        .thread
        .filter(|row| row.thread_id == *thread_id)
        .ok_or_else(|| not_found(ItemRef::Thread(thread_id.clone())))?;
    if thread.state == ThreadState::Resolved
        && !matches!(command, ThreadCommand::ReopenThread { .. })
    {
        return Err(RefusalReason::ThreadResolved {
            thread_id: thread_id.clone(),
        });
    }
    let current = reads.caller_member.filter(|row| {
        row.thread_id == *thread_id
            && row.actor_identity_id == context.actor
            && row.state == MembershipState::Joined
    });
    let may_replace_creator = reads.creator_missing
        && ((reads.can_manage_workspace && context.caller == crate::CallerKind::Person)
            || current.is_some_and(|member| member.role == MemberRole::Participant));
    if matches!(
        command,
        ThreadCommand::ResolveThread { .. }
            | ThreadCommand::ReopenThread { .. }
            | ThreadCommand::AddThreadMember { .. }
    ) && thread.creator != context.actor
        && !may_replace_creator
    {
        return Err(RefusalReason::NotCreator {
            creator: thread.creator.clone(),
        });
    }
    let (item, event, subject, statements) = match command {
        ThreadCommand::CreateThread { .. } => {
            return Err(RefusalReason::InvalidInput {
                field: "createThread".to_owned(),
            });
        }
        ThreadCommand::ReopenThread { .. } => {
            if thread.state == ThreadState::Open {
                return Ok(unchanged());
            }
            (
                ItemRef::Thread(thread_id.clone()),
                "stateChanged",
                None,
                vec![exact(
                    "UPDATE workspace_threads SET state='open',updated_at=? WHERE thread_id=? AND creator=? AND state='resolved'",
                    vec![now(), text(thread_id), text(&thread.creator)],
                )],
            )
        }
        ThreadCommand::ResolveThread { closing_post, .. } => {
            // The closing post lands while the thread is still open, in the same batch.
            let mut statements = match closing_post {
                Some(post) => {
                    require_participant(current, thread_id)?;
                    require_held_addressees(&post.addressees, &reads)?;
                    post_statements(context, thread_id, post, reads.post_addressee_ids)?
                }
                None => vec![],
            };
            statements.push(exact(
                "UPDATE workspace_threads SET state='resolved',updated_at=? WHERE thread_id=? AND creator=? AND state='open'",
                vec![now(), text(thread_id), text(&thread.creator)],
            ));
            (
                ItemRef::Thread(thread_id.clone()),
                "resolved",
                None,
                statements,
            )
        }
        ThreadCommand::JoinThread {
            member_id, role, ..
        } => {
            let statement = if let Some(member) = current {
                // Joining never demotes an existing participant or resets notifications.
                if member.role == *role || member.role == MemberRole::Participant {
                    return Ok(unchanged());
                }
                exact(
                    "UPDATE workspace_thread_members SET member_role='participant',updated_at=? WHERE thread_member_id=? AND left_at IS NULL",
                    vec![now(), text(&member.thread_member_id)],
                )
            } else {
                exact(
                    "INSERT INTO workspace_thread_members (thread_member_id,thread_id,actor_identity_id,member_role,notifications,left_at,created_at,updated_at,created_position) VALUES (?,?,?,?,1,NULL,?,?,(SELECT COALESCE(MAX(created_position),0)+1 FROM workspace_thread_members))",
                    vec![
                        text(member_id),
                        text(thread_id),
                        text(&context.actor),
                        text(member_role_name(*role)),
                        now(),
                        now(),
                    ],
                )
            };
            (
                ItemRef::Thread(thread_id.clone()),
                "joined",
                Some(&context.actor),
                vec![statement],
            )
        }
        ThreadCommand::AddThreadMember {
            member_id,
            actor,
            role,
            ..
        } => {
            let target = reads.target_member.filter(|row| {
                row.thread_id == *thread_id
                    && row.actor_identity_id == *actor
                    && row.state == MembershipState::Joined
            });
            let statement = if let Some(target) = target {
                if target.role == *role {
                    return Ok(unchanged());
                }
                exact(
                    "UPDATE workspace_thread_members SET member_role=?,updated_at=? WHERE thread_member_id=? AND left_at IS NULL",
                    vec![
                        text(member_role_name(*role)),
                        now(),
                        text(&target.thread_member_id),
                    ],
                )
            } else {
                exact(
                    "INSERT INTO workspace_thread_members (thread_member_id,thread_id,actor_identity_id,member_role,notifications,left_at,created_at,updated_at,created_position) VALUES (?,?,?,?,1,NULL,?,?,(SELECT COALESCE(MAX(created_position),0)+1 FROM workspace_thread_members))",
                    vec![
                        text(member_id),
                        text(thread_id),
                        text(actor),
                        text(member_role_name(*role)),
                        now(),
                        now(),
                    ],
                )
            };
            (
                ItemRef::Thread(thread_id.clone()),
                "joined",
                Some(actor),
                vec![statement],
            )
        }
        ThreadCommand::LeaveThread { .. } => {
            let member = current.ok_or_else(|| RefusalReason::NotMember {
                thread_id: thread_id.clone(),
            })?;
            (
                ItemRef::Thread(thread_id.clone()),
                "left",
                Some(&context.actor),
                vec![exact(
                    "UPDATE workspace_thread_members SET left_at=?,updated_at=? WHERE thread_member_id=? AND left_at IS NULL",
                    vec![now(), now(), text(&member.thread_member_id)],
                )],
            )
        }
        ThreadCommand::SetNotifications { setting, .. } => {
            let member = current.ok_or_else(|| RefusalReason::NotMember {
                thread_id: thread_id.clone(),
            })?;
            if member.notifications == *setting {
                return Ok(unchanged());
            }
            (
                ItemRef::Thread(thread_id.clone()),
                if *setting == NotificationSetting::On {
                    "notificationsOn"
                } else {
                    "notificationsOff"
                },
                Some(&context.actor),
                vec![exact(
                    "UPDATE workspace_thread_members SET notifications=?,updated_at=? WHERE thread_member_id=? AND left_at IS NULL",
                    vec![
                        central_storage::SqlValue::Integer(
                            central_storage::SafeInteger::new(i64::from(
                                *setting == NotificationSetting::On,
                            ))
                            .map_err(|_| {
                                RefusalReason::InvalidInput {
                                    field: "notifications".to_owned(),
                                }
                            })?,
                        ),
                        now(),
                        text(&member.thread_member_id),
                    ],
                )],
            )
        }
        ThreadCommand::ThreadPost {
            post_id,
            body,
            addressees,
            ..
        } => {
            require_participant(current, thread_id)?;
            require_held_addressees(addressees, &reads)?;
            (
                ItemRef::Post(post_id.clone()),
                "posted",
                None,
                post_and_activity(
                    context,
                    thread_id,
                    post_id,
                    body,
                    addressees,
                    reads.post_addressee_ids,
                )?,
            )
        }
    };
    let answer = if matches!(command, ThreadCommand::ThreadPost { .. }) {
        RuleAnswer::Created { item: item.clone() }
    } else {
        RuleAnswer::Updated { item: item.clone() }
    };
    Ok(change_metadata(
        plan(context, item, event, statements, answer),
        Some(thread_id),
        None,
        subject,
        None,
    ))
}
fn require_participant(
    current: Option<&ThreadMember>,
    thread_id: &ThreadId,
) -> Result<(), RefusalReason> {
    let member = current.ok_or_else(|| RefusalReason::NotMember {
        thread_id: thread_id.clone(),
    })?;
    if member.role != MemberRole::Participant {
        return Err(RefusalReason::NotParticipant {
            thread_id: thread_id.clone(),
        });
    }
    Ok(())
}
fn require_held_addressees(
    addressees: &[Addressee],
    reads: &ThreadReads<'_>,
) -> Result<(), RefusalReason> {
    for addressee in addressees {
        let held = match addressee {
            Addressee::Actor { .. } => true,
            Addressee::ProjectRole { project_id, role } => reads.project_roles.iter().any(|row| {
                row.project_id == *project_id
                    && row.role == *role
                    && row.state == AssignmentState::Active
            }),
            Addressee::DeliverableRole {
                deliverable_id,
                role,
            } => reads.deliverable_roles.iter().any(|row| {
                row.deliverable_id == *deliverable_id
                    && row.role == *role
                    && row.state == AssignmentState::Active
            }),
        };
        if !held {
            return Err(RefusalReason::UnheldAddressee);
        }
    }
    Ok(())
}
/// A post written inside another thread step: its row and its own `posted`
/// change, attributed to the thread, so readers see it as any other post.
fn post_statements(
    context: &WriteContext,
    thread_id: &ThreadId,
    post: &ThreadPostDraft,
    ids: &[PostAddresseeId],
) -> Result<Vec<GuardedStatement>, RefusalReason> {
    let mut statements = post_and_activity(
        context,
        thread_id,
        &post.post_id,
        &post.body,
        &post.addressees,
        ids,
    )?;
    let mut change = change_row(
        context,
        &post.change_id,
        "posted",
        &ItemRef::Post(post.post_id.clone()),
    );
    if let Some(thread) = change.statement.args.get_mut(4) {
        *thread = text(thread_id);
    }
    statements.push(change);
    Ok(statements)
}

fn activity_millis(context: &WriteContext) -> Result<central_storage::SqlValue, RefusalReason> {
    central_storage::SafeInteger::new(context.now.timestamp_millis())
        .map(central_storage::SqlValue::Integer)
        .map_err(|_| RefusalReason::InvalidInput {
            field: "lastActivityAtMs".to_owned(),
        })
}

const LAST_POST_PREVIEW_CHARS: usize = 280;

fn post_and_activity(
    context: &WriteContext,
    thread_id: &ThreadId,
    post_id: &workspace_model::PostId,
    body: &workspace_model::PostText,
    addressees: &[Addressee],
    ids: &[PostAddresseeId],
) -> Result<Vec<GuardedStatement>, RefusalReason> {
    let encoded = encode_json(&addressees).map_err(|error| RefusalReason::InvalidInput {
        field: error.field.to_owned(),
    })?;
    let now = || text(context.now.to_rfc3339());
    let preview: String = body
        .as_str()
        .chars()
        .take(LAST_POST_PREVIEW_CHARS)
        .collect();
    let mut statements = vec![
        exact(
            "INSERT INTO workspace_posts (post_id,thread_id,author,body,addressees,created_at,updated_at,created_position) VALUES (?,?,?,?,?,?,?,(SELECT COALESCE(MAX(position),0)+1 FROM workspace_changes))",
            vec![
                text(post_id),
                text(thread_id),
                text(&context.actor),
                text(body.as_str()),
                text(encoded),
                now(),
                now(),
            ],
        ),
        exact(
            "UPDATE workspace_threads SET post_count = post_count + 1, last_activity_at_ms = MAX(last_activity_at_ms, ?), last_post_at = ?, last_post_preview = ?, updated_at = ? WHERE thread_id = ?",
            vec![
                activity_millis(context)?,
                now(),
                text(preview),
                now(),
                text(thread_id),
            ],
        ),
    ];
    // A post retains its original addressees. Its index needs each target
    // only once, in first-seen order, independent of who holds a role today.
    let mut seen = BTreeSet::new();
    let mut ids = ids.iter();
    for target in addressees {
        let (kind, target_id, role) = match target {
            Addressee::Actor { actor_identity_id } => ("actor", actor_identity_id.as_str(), ""),
            Addressee::ProjectRole { project_id, role } => {
                ("projectRole", project_id.as_str(), project_role_name(*role))
            }
            Addressee::DeliverableRole {
                deliverable_id,
                role,
            } => (
                "deliverableRole",
                deliverable_id.as_str(),
                deliverable_role_name(*role),
            ),
        };
        if !seen.insert((kind, target_id, role)) {
            continue;
        }
        let id = ids.next().ok_or_else(|| RefusalReason::InvalidInput {
            field: "postAddresseeIds".to_owned(),
        })?;
        statements.push(exact(
            "INSERT INTO workspace_post_addressees (post_addressee_id,post_id,target_kind,target_id,target_role,created_at,updated_at) VALUES (?,?,?,?,?,?,?)",
            vec![text(id),text(post_id),text(kind),text(target_id),text(role),now(),now()],
        ));
    }
    Ok(statements)
}

const fn member_role_name(role: MemberRole) -> &'static str {
    match role {
        MemberRole::Participant => "participant",
        MemberRole::Observer => "observer",
    }
}

#[cfg(test)]
#[path = "thread_rules_test.rs"]
mod tests;

#[cfg(test)]
#[path = "board/thread_authority_test.rs"]
mod authority_tests;
