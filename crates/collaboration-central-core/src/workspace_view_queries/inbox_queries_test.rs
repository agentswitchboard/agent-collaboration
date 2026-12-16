//! Histories with creator and non-creator memberships and independent read marks.
use super::{Cmd, History, Org, Sequence, Thread, id, m, value};

pub(super) async fn open_threads(history: &mut History<'_>, matching: &str) {
    for (n, area, actor) in [(40, 10, 2), (43, 11, 3)] {
        history
            .thread(
                actor,
                Thread::CreateThread {
                    thread_id: id(n),
                    member_id: id(n + 2),
                    area_id: id(area),
                    title: value("Thread"),
                    first_post: m::ThreadPostDraft {
                        post_id: id(n + 1),
                        change_id: id(500 + n),
                        body: value(matching),
                        addressees: vec![],
                    },
                },
                area,
            )
            .await;
    }
    history
        .thread(
            2,
            Thread::AddThreadMember {
                thread_id: id(40),
                member_id: id(47),
                actor: id(3),
                role: m::MemberRole::Observer,
            },
            40,
        )
        .await;
    history
        .thread(3, Thread::LeaveThread { thread_id: id(40) }, 40)
        .await;
    history
        .thread(
            3,
            Thread::JoinThread {
                thread_id: id(40),
                member_id: id(46),
                role: m::MemberRole::Participant,
            },
            40,
        )
        .await;
}

pub(super) async fn apply_actions(history: &mut History<'_>, case: &Sequence<'_>, matching: &str) {
    for (i, action) in case.actions.iter().enumerate() {
        let n = 100 + u64::try_from(i).unwrap();
        match action {
            0 | 1 => {
                history
                    .thread(
                        2,
                        Thread::ThreadPost {
                            post_id: id(n),
                            thread_id: id(40),
                            body: value(if *action == 0 { matching } else { "Other" }),
                            addressees: vec![],
                        },
                        40,
                    )
                    .await
            }
            2 => {
                history
                    .thread(
                        3,
                        Thread::SetNotifications {
                            thread_id: id(40),
                            setting: m::NotificationSetting::Off,
                        },
                        40,
                    )
                    .await
            }
            3 => {
                history
                    .thread(
                        3,
                        Thread::SetNotifications {
                            thread_id: id(40),
                            setting: m::NotificationSetting::On,
                        },
                        40,
                    )
                    .await
            }
            4 => {
                history
                    .thread(
                        2,
                        Thread::JoinThread {
                            thread_id: id(43),
                            member_id: id(n),
                            role: m::MemberRole::Observer,
                        },
                        43,
                    )
                    .await
            }
            _ => {
                history
                    .organize(
                        Org::CreateInitiative {
                            initiative_id: id(n),
                            name: value(matching),
                            description: value("Other"),
                        },
                        0,
                    )
                    .await
            }
        }
    }
    for (actor, scope, through) in [
        (2, m::ReadScope::Inbox, case.mark / 2),
        (2, m::ReadScope::Thread { thread_id: id(40) }, case.mark),
        (3, m::ReadScope::Inbox, 1),
    ] {
        history
            .apply(
                actor,
                Cmd::MarkRead {
                    scope,
                    through: through.try_into().unwrap(),
                },
                include_str!("../workspace_sql/read_marks.sql"),
                0,
                0,
            )
            .await;
    }
}
