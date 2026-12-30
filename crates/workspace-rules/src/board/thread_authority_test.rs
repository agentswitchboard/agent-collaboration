use super::{ThreadReads, change_thread};
use crate::fixtures::{context, id, member, thread};
use crate::statement_plans::text;
use workspace_model::{
    MemberRole, MembershipState, RefusalReason, RuleAnswer, ThreadCommand, ThreadState,
};

#[test]
fn only_joined_participants_or_workspace_administrators_may_replace_a_missing_creator() {
    use crate::CallerKind::{Person, Session};
    let mut caller = context();
    caller.actor = id(99);
    let mut thread = thread();
    let participant = member(id(99), MemberRole::Participant);
    let observer = member(id(99), MemberRole::Observer);
    let mut left = participant.clone();
    left.state = MembershipState::Left { at: caller.now };
    let foreign_actor = member(id(97), MemberRole::Participant);
    let mut foreign_thread = participant.clone();
    foreign_thread.thread_id = id(50);
    let mut cases = 0;
    for (state, command) in [
        (
            ThreadState::Open,
            ThreadCommand::ResolveThread {
                thread_id: id(8),
                closing_post: None,
            },
        ),
        (
            ThreadState::Open,
            ThreadCommand::AddThreadMember {
                thread_id: id(8),
                member_id: id(47),
                actor: id(3),
                role: MemberRole::Observer,
            },
        ),
        (
            ThreadState::Resolved,
            ThreadCommand::ReopenThread { thread_id: id(8) },
        ),
    ] {
        thread.state = state;
        for (kind, creator_missing, can_manage_workspace, caller_member, allowed) in [
            (Session, false, false, Some(&participant), false),
            (Person, false, true, None, false),
            (Session, true, false, Some(&participant), true),
            (Person, true, true, None, true),
            (Session, true, true, None, false),
            (Session, true, false, Some(&observer), false),
            (Session, true, false, Some(&left), false),
            (Session, true, false, Some(&foreign_actor), false),
            (Session, true, false, Some(&foreign_thread), false),
            (Person, true, false, None, false),
        ] {
            caller.caller = kind;
            let result = change_thread(
                &caller,
                &command,
                ThreadReads {
                    thread: Some(&thread),
                    caller_member,
                    creator_missing,
                    can_manage_workspace,
                    ..Default::default()
                },
            );
            if allowed {
                let plan = result.unwrap();
                assert_eq!(plan.batch.statements.len(), 2);
                let mutation = &plan.batch.statements[0].statement;
                if !matches!(command, ThreadCommand::AddThreadMember { .. }) {
                    assert_eq!(mutation.args[2], text(&thread.creator));
                }
                assert_eq!(
                    plan.batch.statements[1].statement.args[6],
                    text(&caller.actor)
                );
            } else {
                assert_eq!(
                    result.unwrap_err(),
                    RefusalReason::NotCreator { creator: id(2) }
                );
            }
            cases += 1;
        }
    }
    assert_eq!(cases, 30);
}

#[test]
fn creator_reopens_a_resolved_thread_once() {
    let mut thread = thread();
    let reopen = ThreadCommand::ReopenThread { thread_id: id(8) };
    let apply = |thread: &workspace_model::Thread| {
        change_thread(
            &context(),
            &reopen,
            ThreadReads {
                thread: Some(thread),
                ..Default::default()
            },
        )
    };
    thread.state = ThreadState::Resolved;
    let result = apply(&thread).unwrap();
    let update = &result.batch.statements[0].statement;
    assert_eq!(
        update.sql,
        "UPDATE workspace_threads SET state='open',updated_at=? WHERE thread_id=? AND creator=? AND state='resolved'"
    );
    assert_eq!(update.args[1], text(&thread.thread_id));
    assert_eq!(
        result.batch.statements[1].statement.args[1],
        text("stateChanged")
    );
    thread.state = ThreadState::Open;
    let again = apply(&thread).unwrap();
    assert_eq!(again.answer, RuleAnswer::Unchanged);
    assert!(again.batch.statements.is_empty());
}
