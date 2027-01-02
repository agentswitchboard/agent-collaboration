//! The generator uses real rule batches and the production write-preparation SQL.
//! IDs deliberately do not sort in insertion order, especially after a rejoin.
use super::tests::{bound, id, plan, read};
use super::text;
use crate::workspace_rule_dispatch::ResolvedOperation;
use central_storage::{SqlValue, Statement};
use sqlx::SqliteConnection;
use workspace_model::{
    self as m, OrganizationCommand as Org, RoleCommand as Role, ThreadCommand as Thread,
    WorkspaceCommand as Cmd,
};
use workspace_rules::{CallerKind, WriteContext};

pub(super) fn context(actor: u64, change: u64) -> WriteContext {
    WriteContext {
        workspace_id: id(1),
        actor: id(actor),
        caller: CallerKind::Session,
        change_id: id(change),
        now: "2026-12-10T00:00:00Z".parse().unwrap(),
    }
}

struct History<'a> {
    db: &'a mut SqliteConnection,
    next: u64,
    explain: bool,
    ordinal_inserts: usize,
}
impl History<'_> {
    async fn apply(
        &mut self,
        actor: u64,
        command: Cmd,
        sql: &'static str,
        first: u64,
        second: u64,
    ) {
        self.next += 1;
        let ctx = context(actor, 1000 + self.next);
        let key = |n| {
            if n == 0 {
                SqlValue::Null
            } else {
                text(id::<m::AreaId>(n))
            }
        };
        let rows = read(
            self.db,
            Statement {
                sql,
                args: vec![
                    text(&ctx.workspace_id),
                    key(first),
                    key(second),
                    text(&ctx.actor),
                ],
            },
        )
        .await;
        let tag_ids = match &command {
            Cmd::WorkLog(m::WorkLogCommand::Add { tags, .. }) => (0..tags.len())
                .map(|i| id(2000 + self.next * 10 + u64::try_from(i).unwrap()))
                .collect(),
            _ => vec![],
        };
        let resolved = ResolvedOperation {
            initiative_project_ids: vec![],
            creator_missing: false,
            can_manage_workspace: false,
            command,
            tag_ids,
            post_addressee_ids: vec![],
            read_mark_id: id(3000 + self.next),
        };
        let batch = crate::workspace_rule_inputs::run_rule(&ctx, &resolved, &rows)
            .unwrap_or_else(|reason| panic!("{:?}: {reason:?}", resolved.command))
            .batch;
        for step in batch.statements {
            let Statement { sql, args } = step.statement;
            if self.explain {
                for table in ["thread_members", "project_roles", "deliverable_roles"] {
                    if sql.starts_with(&format!("INSERT INTO workspace_{table} ")) {
                        let details = plan(
                            self.db,
                            Statement {
                                sql,
                                args: args.clone(),
                            },
                        )
                        .await;
                        assert!(
                            details.contains(&format!(
                                "SEARCH workspace_{table} USING COVERING INDEX {table}_by_position"
                            )),
                            "{details}"
                        );
                        assert!(
                            !details.contains(&format!("SCAN workspace_{table}")),
                            "{details}"
                        );
                        self.ordinal_inserts += 1;
                    }
                }
            }
            let result = bound(sql, args)
                .execute(&mut *self.db)
                .await
                .unwrap_or_else(|e| panic!("{sql}: {e}"));
            assert!(step.expect.admits(result.rows_affected()), "{sql}");
        }
    }

    async fn organize(&mut self, cmd: Org, parent: u64) {
        self.apply(
            2,
            Cmd::Organization(cmd),
            include_str!("../workspace_sql/organization.sql"),
            parent,
            0,
        )
        .await;
    }

    async fn thread(&mut self, actor: u64, cmd: Thread, parent: u64) {
        self.apply(
            actor,
            Cmd::Thread(cmd),
            include_str!("../workspace_sql/threads.sql"),
            parent,
            0,
        )
        .await;
    }
    async fn roles(&mut self) {
        let roles = include_str!("../workspace_sql/roles.sql");
        let project = m::ProjectRole::Advisor;
        let deliverable = m::DeliverableRole::Reviewer;
        for n in [55, 51] {
            self.apply(
                2,
                Cmd::Role(Role::GrantProject {
                    assignment_id: id(n + 1),
                    project_id: id(20),
                    role: project,
                    holder: id(3),
                }),
                roles,
                20,
                0,
            )
            .await;
            self.apply(
                2,
                Cmd::Role(Role::GrantDeliverable {
                    assignment_id: id(n),
                    deliverable_id: id(30),
                    role: deliverable,
                    holder: id(3),
                }),
                roles,
                30,
                0,
            )
            .await;
            if n == 55 {
                self.apply(
                    2,
                    Cmd::Role(Role::ReleaseProject {
                        project_id: id(20),
                        role: project,
                    }),
                    roles,
                    20,
                    0,
                )
                .await;
                self.apply(
                    2,
                    Cmd::Role(Role::ReleaseDeliverable {
                        deliverable_id: id(30),
                        role: deliverable,
                    }),
                    roles,
                    30,
                    0,
                )
                .await;
            }
        }
    }

    async fn relations(&mut self, remove: bool) {
        let sql = include_str!("../workspace_sql/relations.sql");
        let target = m::ReferenceTarget::try_from(m::ItemRef::Thread(id(40))).unwrap();
        self.apply(
            2,
            Cmd::Backlog(m::BacklogCommand::Add {
                item_id: id(70),
                area_id: id(10),
                title: value("Backlog"),
                description: value("Details"),
            }),
            include_str!("../workspace_sql/backlog.sql"),
            10,
            0,
        )
        .await;
        let reference = m::Reference {
            reference_id: id(71),
            source: m::ReferenceSource::BacklogItem(id(70)),
            target,
            details: None,
        };
        self.apply(
            2,
            Cmd::Backlog(m::BacklogCommand::Close {
                item_id: id(70),
                note: value("Done"),
                link: Some(m::BacklogClosingReference {
                    reference,
                    change_id: id(72),
                }),
            }),
            sql,
            70,
            40,
        )
        .await;
        let reference = m::Reference {
            reference_id: id(73),
            source: m::ReferenceSource::Thread(id(40)),
            target: m::ItemRef::Thread(id(43)).try_into().unwrap(),
            details: None,
        };
        self.apply(
            2,
            Cmd::Reference(m::ReferenceCommand::AddReference { reference }),
            sql,
            40,
            43,
        )
        .await;
        for n in [80, 81] {
            let link = m::ExternalLink {
                link_id: id(n),
                source: m::ReferenceSource::Thread(id(40)),
                url: format!("https://example.invalid/{n}"),
                title: "Link".into(),
                details: None,
            };
            self.apply(
                2,
                Cmd::Reference(m::ReferenceCommand::AddLink { link }),
                sql,
                40,
                0,
            )
            .await;
        }
        if remove {
            self.apply(
                2,
                Cmd::Reference(m::ReferenceCommand::RemoveLink { link_id: id(81) }),
                sql,
                81,
                0,
            )
            .await;
        }
    }
}

fn value<T: TryFrom<String>>(s: &str) -> T
where
    T::Error: std::fmt::Debug,
{
    T::try_from(s.to_owned()).unwrap()
}

pub(super) struct Sequence<'a> {
    pub needle: &'a str,
    pub actions: &'a [u8],
    pub mark: u64,
    pub archive: bool,
    pub remove: bool,
}

pub(super) async fn populate(db: &mut SqliteConnection, case: Sequence<'_>, explain: bool) {
    let mut history = History {
        db,
        next: 0,
        explain,
        ordinal_inserts: 0,
    };
    let needle = case.needle;
    let matching = format!("Prefix {needle} suffix");
    for n in [10, 11, 12, 13] {
        let name = if n >= 12 { matching.as_str() } else { "Other" };
        history
            .organize(
                Org::CreateArea {
                    area_id: id(n),
                    name: value(name),
                    description: value(needle),
                },
                0,
            )
            .await;
    }
    if case.archive {
        history
            .organize(Org::ArchiveArea { area_id: id(13) }, 13)
            .await;
    }
    history
        .organize(
            Org::CreateInitiative {
                initiative_id: id(15),
                name: value("Other"),
                description: value(needle),
            },
            0,
        )
        .await;
    for n in [20, 22, 24] {
        let title = if n == 24 { matching.as_str() } else { "Other" };
        history
            .organize(
                Org::CreateProject {
                    project_id: id(n),
                    area_id: id(10),
                    title: value(title),
                    description: value(needle),
                    lead: id(2),
                    role_id: id(n + 1),
                },
                10,
            )
            .await;
    }
    for n in [30, 32] {
        history
            .organize(
                Org::CreateDeliverable {
                    deliverable_id: id(n),
                    project_id: id(20),
                    title: value("Work"),
                },
                20,
            )
            .await;
        history
            .organize(
                Org::CreateIssue {
                    issue_id: id(n + 1),
                    deliverable_id: id(n),
                    title: value("Issue"),
                },
                n,
            )
            .await;
    }
    history
        .apply(
            2,
            Cmd::Dependency(m::DependencyCommand::Add {
                dependency_id: id(34),
                blocking: id(32),
                blocked: id(30),
            }),
            include_str!("../workspace_sql/dependencies.sql"),
            32,
            30,
        )
        .await;
    inbox::open_threads(&mut history, &matching).await;
    history.roles().await;
    for (entry, tags) in [(60, vec![value("z"), value("a")]), (61, vec![value("a")])] {
        history
            .apply(
                2,
                Cmd::WorkLog(m::WorkLogCommand::Add {
                    entry_id: id(entry),
                    project_id: id(20),
                    body: value("Log"),
                    tags,
                    category: m::WorkLogCategory::Log,
                    supersedes: None,
                    deliverable_id: None,
                }),
                include_str!("../workspace_sql/work_log.sql"),
                20,
                0,
            )
            .await;
    }
    history.relations(case.remove).await;
    inbox::apply_actions(&mut history, &case, &matching).await;
    if explain {
        assert_eq!(history.ordinal_inserts, 11);
    }
}

#[tokio::test]
async fn ordinal_writes_seek_the_rightmost_position() {
    let mut db = super::tests::database().await;
    populate(
        &mut db,
        Sequence {
            needle: "Hit",
            actions: &[],
            mark: 1,
            archive: false,
            remove: false,
        },
        true,
    )
    .await;
}

#[path = "inbox_queries_test.rs"]
mod inbox;
