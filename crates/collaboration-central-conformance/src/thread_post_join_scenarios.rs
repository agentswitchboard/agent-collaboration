//! T-0307 on either host: a session that posts to an open thread becomes its
//! participant in the same step, and a refused post joins nothing.
use central_storage::SqlValue;
use workspace_model as m;

use crate::ConformanceResult as Result;

/// Who makes a call. The poster starts as a member of nothing.
#[derive(Clone, Copy, Debug)]
pub enum ThreadCaller {
    Creator,
    Poster,
}

pub trait ThreadPostHost {
    /// One workspace write with a request id numbered `request`.
    fn call(
        &self,
        caller: ThreadCaller,
        request: u32,
        operation: m::WorkspaceOperation,
    ) -> impl Future<Output = m::WorkspaceReply>;

    /// Rows of one read on the workspace's own store.
    fn inspect(
        &self,
        sql: &'static str,
        args: Vec<SqlValue>,
    ) -> impl Future<Output = Vec<Vec<SqlValue>>>;
}

/// One membership row: its id, role, whether it notifies, and whether it was left.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Membership {
    member_id: String,
    role: String,
    notifies: bool,
    left: bool,
}

struct Scenario<'host, Host> {
    host: &'host Host,
    poster: &'host m::ActorIdentityId,
    area: m::AreaId,
}

pub async fn check_thread_post_join(
    host: &impl ThreadPostHost,
    poster: &m::ActorIdentityId,
) -> Result<()> {
    let area = m::WorkspaceOperation::CreateArea {
        name: "Auto-join".to_owned().try_into()?,
        description: "Threads".to_owned().try_into()?,
    };
    let (m::ItemRef::Area(area), _) = created(host.call(ThreadCaller::Creator, 9_100, area).await)?
    else {
        return Err("expected an area".into());
    };
    let scenario = Scenario { host, poster, area };
    scenario.a_new_poster_joins_once().await?;
    scenario.an_observer_is_lifted_in_place().await?;
    scenario.a_refused_post_joins_nothing().await
}

impl<Host: ThreadPostHost> Scenario<'_, Host> {
    async fn a_new_poster_joins_once(&self) -> Result<()> {
        let thread = self.thread(9_110, "New poster").await?;
        let before = self.newest_position().await?;

        // The first post is two changes: the join, then the post.
        let first = self.post(9_111, &thread, "First", vec![]).await;
        let (_, position) = created(first.clone())?;
        assert_eq!(position, before + 2);
        assert_eq!(
            self.changes_after(before).await?,
            [change("joined", &thread), change("posted", &thread)]
        );
        let joined = self.memberships(&thread).await?;
        let [member] = joined.as_slice() else {
            return Err(format!("expected one membership: {joined:?}").into());
        };
        assert_eq!(
            (member.role.as_str(), member.notifies, member.left),
            ("participant", true, false)
        );

        // The same request answers as before and writes nothing.
        let replayed = self.post(9_111, &thread, "First", vec![]).await;
        assert_eq!(replayed, first);
        assert_eq!(self.newest_position().await?, position);
        assert_eq!(self.memberships(&thread).await?, joined);

        // A participant's post stays one change.
        let (_, next) = created(self.post(9_112, &thread, "Second", vec![]).await)?;
        assert_eq!(next, position + 1);
        assert_eq!(self.memberships(&thread).await?, joined);

        // Someone who left joins again, as a new membership.
        let leave = m::WorkspaceOperation::LeaveThread {
            thread_id: thread.clone(),
        };
        self.host.call(ThreadCaller::Poster, 9_113, leave).await;
        let (_, back) = created(self.post(9_114, &thread, "Back", vec![]).await)?;
        assert_eq!(back, next + 3, "the leave, the join, then the post");
        let again = self.memberships(&thread).await?;
        let [old, new] = again.as_slice() else {
            return Err(format!("expected a second membership: {again:?}").into());
        };
        assert!(old.left && !new.left && old.member_id != new.member_id);
        Ok(())
    }

    async fn an_observer_is_lifted_in_place(&self) -> Result<()> {
        let thread = self.thread(9_120, "Observer").await?;
        for (request, operation) in [
            (
                9_121,
                m::WorkspaceOperation::JoinThread {
                    thread_id: thread.clone(),
                    role: m::MemberRole::Observer,
                },
            ),
            (
                9_122,
                m::WorkspaceOperation::SetNotifications {
                    thread_id: thread.clone(),
                    setting: m::NotificationSetting::Off,
                },
            ),
        ] {
            self.host
                .call(ThreadCaller::Poster, request, operation)
                .await;
        }
        let observing = self.memberships(&thread).await?;
        assert_eq!(
            observing
                .iter()
                .map(|row| row.role.as_str())
                .collect::<Vec<_>>(),
            ["observer"]
        );
        let before = self.newest_position().await?;

        let (_, position) = created(self.post(9_123, &thread, "Speaks up", vec![]).await)?;

        assert_eq!(position, before + 2);
        let lifted: Vec<_> = observing
            .into_iter()
            .map(|row| Membership {
                role: "participant".to_owned(),
                ..row
            })
            .collect();
        assert_eq!(
            self.memberships(&thread).await?,
            lifted,
            "the observer keeps the same member id and notification choice"
        );
        Ok(())
    }

    async fn a_refused_post_joins_nothing(&self) -> Result<()> {
        let open = self.thread(9_130, "Open").await?;
        let resolved = self.thread(9_131, "Resolved").await?;
        let resolve = m::WorkspaceOperation::ResolveThread {
            thread_id: resolved.clone(),
            closing_post: None,
        };
        self.host.call(ThreadCaller::Creator, 9_132, resolve).await;
        let project = m::WorkspaceOperation::CreateProject {
            area_id: self.area.clone(),
            title: "Unheld roles".to_owned().try_into()?,
            description: "No advisor".to_owned().try_into()?,
            lead: None,
        };
        let (m::ItemRef::Project(project_id), _) =
            created(self.host.call(ThreadCaller::Creator, 9_133, project).await)?
        else {
            return Err("expected a project".into());
        };
        let missing: m::ThreadId = "019f0000-0000-7000-8000-00000000e307".parse()?;
        let unheld = m::Addressee::ProjectRole {
            project_id,
            role: m::ProjectRole::Advisor,
        };
        let before = self.newest_position().await?;

        let refusals = [
            self.post(9_134, &missing, "Nowhere", vec![]).await.result,
            self.post(9_135, &resolved, "Too late", vec![]).await.result,
            self.post(9_136, &open, "To nobody", vec![unheld])
                .await
                .result,
        ];

        let [not_found, thread_resolved, unheld_addressee] = &refusals;
        assert!(
            matches!(not_found, m::WorkspaceResult::NotFound { item: m::ItemRef::Thread(id), .. } if *id == missing),
            "{not_found:?}"
        );
        assert_eq!(
            *thread_resolved,
            m::WorkspaceResult::Refused(m::RefusalReason::ThreadResolved {
                thread_id: resolved.clone()
            })
        );
        assert_eq!(
            *unheld_addressee,
            m::WorkspaceResult::Refused(m::RefusalReason::UnheldAddressee)
        );
        assert_eq!(self.newest_position().await?, before);
        for thread in [&missing, &resolved, &open] {
            assert!(self.memberships(thread).await?.is_empty(), "{thread}");
        }
        Ok(())
    }

    async fn thread(&self, request: u32, title: &str) -> Result<m::ThreadId> {
        let create = m::WorkspaceOperation::CreateThread {
            area_id: self.area.clone(),
            title: title.to_owned().try_into()?,
            body: "Opening".to_owned().try_into()?,
            addressees: vec![],
        };
        match created(self.host.call(ThreadCaller::Creator, request, create).await)? {
            (m::ItemRef::Thread(thread), _) => Ok(thread),
            other => Err(format!("expected a thread: {other:?}").into()),
        }
    }

    async fn post(
        &self,
        request: u32,
        thread: &m::ThreadId,
        body: &str,
        addressees: Vec<m::Addressee>,
    ) -> m::WorkspaceReply {
        #[expect(
            clippy::unwrap_used,
            reason = "every scenario body is a short nonempty literal"
        )]
        let body = body.to_owned().try_into().unwrap();
        self.host
            .call(
                ThreadCaller::Poster,
                request,
                m::WorkspaceOperation::ThreadPost {
                    thread_id: thread.clone(),
                    body,
                    addressees,
                },
            )
            .await
    }

    async fn newest_position(&self) -> Result<u64> {
        let rows = self
            .host
            .inspect(
                "SELECT COALESCE(MAX(position),0) FROM workspace_changes",
                vec![],
            )
            .await;
        match rows.as_slice() {
            [row] => match row.as_slice() {
                [SqlValue::Integer(position)] => Ok(u64::try_from(position.get())?),
                other => Err(format!("position encoding: {other:?}").into()),
            },
            other => Err(format!("one newest position: {other:?}").into()),
        }
    }

    /// The kind and thread of every change after `position`, oldest first.
    async fn changes_after(&self, position: u64) -> Result<Vec<Vec<SqlValue>>> {
        let after = SqlValue::Integer(i64::try_from(position)?.try_into()?);
        Ok(self
            .host
            .inspect(
                "SELECT change_kind,thread_id FROM workspace_changes WHERE position>? ORDER BY position",
                vec![after],
            )
            .await)
    }

    async fn memberships(&self, thread: &m::ThreadId) -> Result<Vec<Membership>> {
        let rows = self
            .host
            .inspect(
                "SELECT thread_member_id,member_role,notifications,left_at IS NOT NULL FROM workspace_thread_members WHERE thread_id=? AND actor_identity_id=? ORDER BY created_position",
                vec![text(thread), text(self.poster)],
            )
            .await;
        rows.into_iter()
            .map(|row| match row.as_slice() {
                [
                    SqlValue::Text(member_id),
                    SqlValue::Text(role),
                    SqlValue::Integer(notifies),
                    SqlValue::Integer(left),
                ] => Ok(Membership {
                    member_id: member_id.clone(),
                    role: role.clone(),
                    notifies: notifies.get() == 1,
                    left: left.get() == 1,
                }),
                other => Err(format!("membership encoding: {other:?}").into()),
            })
            .collect()
    }
}

fn created(reply: m::WorkspaceReply) -> Result<(m::ItemRef, u64)> {
    match reply.result {
        m::WorkspaceResult::Done(m::WorkspaceAnswer::Created { item, position }) => {
            Ok((item, position.get()))
        }
        other => Err(format!("expected a created item: {other:?}").into()),
    }
}

fn change(kind: &str, thread: &m::ThreadId) -> Vec<SqlValue> {
    vec![text(kind), text(thread)]
}

fn text(value: impl ToString) -> SqlValue {
    SqlValue::Text(value.to_string())
}
