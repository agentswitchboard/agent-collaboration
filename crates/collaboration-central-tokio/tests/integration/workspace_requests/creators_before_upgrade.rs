//! Threads and their creators as the release before Central migration 0025 stored them, then opened
//! by this build. The upgrade drops the creators' identities; their threads must stay readable.
use super::*;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, StatementBatch,
};
use collaboration_central_tokio::{ObjectStorage, TokioWorkspaceHost};
use fleet_storage_schema::workspace_migrations::{central_migrator, workspace_migrator};
use sqlx::migrate::Migrator;
use std::sync::Arc;

/// The newest migrations of 0.1.179, the last release that still knew these creators.
const LAST_CENTRAL: i64 = 16;
const LAST_WORKSPACE: i64 = 1;
const OLD_THREADS: u32 = 12;
const AT: &str = "2026-11-10T00:00:00.000Z";

fn up_to(migrator: &Migrator, last: i64) -> Arc<Migrator> {
    Arc::new(Migrator::with_migrations(
        migrator
            .iter()
            .filter(|step| step.version <= last)
            .cloned()
            .collect(),
    ))
}

fn one(sql: &'static str, args: Vec<SqlValue>) -> GuardedStatement {
    GuardedStatement {
        statement: Statement { sql, args },
        expect: RowExpectation::Exactly(1),
    }
}

async fn apply(store: &ObjectStorage, statements: Vec<GuardedStatement>) {
    let outcome = store
        .run_batch(StatementBatch {
            statements,
            alarm: AlarmUpdate::Unchanged,
        })
        .await
        .unwrap();
    assert!(
        matches!(outcome, BatchOutcome::Applied { .. }),
        "{outcome:?}"
    );
}

fn creator(n: u32) -> m::ActorIdentityId {
    id(0xa000 + n % 3)
}

/// Both stores as 0.1.179 left them: three creators, one area, twelve threads of two posts each.
async fn fill_old_stores(root: &std::path::Path) {
    let central = root.join("central");
    let workspaces = root.join("workspace-stores");
    std::fs::create_dir_all(&central).unwrap();
    std::fs::create_dir_all(&workspaces).unwrap();
    let store = ObjectStorage::new(
        central.join(format!("{}.sqlite", organization().as_str())),
        up_to(&central_migrator(), LAST_CENTRAL),
    );
    let identities = (0..3)
        .map(|n| {
            one(
                "INSERT INTO access_actor_identities(actor_identity_id,identity_kind,identity,created_at,updated_at) VALUES (?1,'agentSession',?2,?3,?3)",
                vec![
                    text(creator(n)),
                    text(format!(r#"{{"kind":"agentSession","session":{{"machineId":"{}","sessionId":"old-{n}"}}}}"#, id::<workspace_ids::MachineId>(2))),
                    text(AT),
                ],
            )
        })
        .collect();
    apply(&store, identities).await;
    store.close().await;

    let store = ObjectStorage::new(
        workspaces.join(format!("{}.sqlite", id::<m::WorkspaceId>(10))),
        up_to(&workspace_migrator(), LAST_WORKSPACE),
    );
    let area = id::<m::AreaId>(0xa100);
    let change = |n: u32,
                  position: u32,
                  kind: &str,
                  item: &str,
                  item_id: SqlValue,
                  thread: SqlValue,
                  actor: SqlValue| {
        one(
            "INSERT INTO workspace_changes(change_id,position,change_kind,item_kind,item_id,thread_id,actor,created_at,updated_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?8)",
            vec![
                text(id::<m::ChangeId>(0xb000 + n)),
                SqlValue::Integer(i64::from(position).try_into().unwrap()),
                text(kind),
                text(item),
                item_id,
                thread,
                actor,
                text(AT),
            ],
        )
    };
    let mut rows = vec![
        one(
            "INSERT INTO workspace_areas(area_id,name,description,state,created_at,updated_at) VALUES (?1,'Old area','Old work','open',?2,?2)",
            vec![text(&area), text(AT)],
        ),
        change(
            1,
            1,
            "created",
            "area",
            text(&area),
            SqlValue::Null,
            text(creator(0)),
        ),
    ];
    let mut position = 1;
    for n in 0..OLD_THREADS {
        let thread = id::<m::ThreadId>(0xa200 + n);
        rows.push(one(
            "INSERT INTO workspace_threads(thread_id,area_id,title,creator,state,created_at,updated_at) VALUES (?1,?2,?3,?4,'open',?5,?5)",
            vec![text(&thread), text(&area), text(format!("Old thread {n}")), text(creator(n)), text(AT)],
        ));
        position += 1;
        rows.push(change(
            position,
            position,
            "created",
            "thread",
            text(&thread),
            text(&thread),
            text(creator(n)),
        ));
        rows.push(one(
            "INSERT INTO workspace_thread_members(thread_member_id,thread_id,actor_identity_id,member_role,notifications,created_at,updated_at) VALUES (?1,?2,?3,'participant',1,?4,?4)",
            vec![text(id::<m::ThreadMemberId>(0xa300 + n)), text(&thread), text(creator(n)), text(AT)],
        ));
        position += 1;
        let mut joined = change(
            position,
            position,
            "joined",
            "thread",
            text(&thread),
            text(&thread),
            text(creator(n)),
        );
        joined.statement.sql = "INSERT INTO workspace_changes(change_id,position,change_kind,item_kind,item_id,thread_id,actor,subject_actor,created_at,updated_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?7,?8,?8)";
        rows.push(joined);
        for half in 0..2 {
            let post = id::<m::PostId>(0xa400 + 2 * n + half);
            // The second post is by another of the three, addressed to the thread's creator.
            let author = creator(n + half);
            let addressees = if half == 0 {
                "[]".to_owned()
            } else {
                format!(r#"[{{"kind":"actor","actorIdentityId":"{}"}}]"#, creator(n))
            };
            rows.push(one(
                "INSERT INTO workspace_posts(post_id,thread_id,author,body,addressees,created_at,updated_at) VALUES (?1,?2,?3,?4,?5,?6,?6)",
                vec![text(&post), text(&thread), text(&author), text(format!("Old post {n}.{half}")), text(addressees), text(AT)],
            ));
            position += 1;
            rows.push(change(
                position,
                position,
                "posted",
                "post",
                text(&post),
                text(&thread),
                text(&author),
            ));
        }
    }
    apply(&store, rows).await;
    store.close().await;
}

async fn upgraded() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    fill_old_stores(root.path()).await;
    let now = 1_794_571_200;
    let clock = Arc::new(
        router_clock::GatedClock::starting_at(runtime_primitives::SyncTime::from_unix_millis(
            now * 1000,
        ))
        .unwrap(),
    );
    let keys = signed::SignInKeys::start().await.unwrap();
    let host =
        TokioWorkspaceHost::open_with_signin(root.path(), clock.clone(), settings(&keys.url))
            .await
            .unwrap();
    host.central(&organization())
        .await
        .unwrap()
        .provision_organization(&fleet_contracts::ProvisionOrganization {
            organization_id: organization(),
            organization_statement: signed::stamp(organization().as_str(), now - 3600)
                .unwrap()
                .try_into()
                .unwrap(),
        })
        .await
        .unwrap();
    seed_machine(&host, &id(2), 4, now).await;
    let caller = authenticated(
        &host,
        m::Caller::Session(workspace_ids::SessionRef {
            machine_id: id(2),
            session_id: "test-session".to_owned().try_into().unwrap(),
        }),
        &id::<m::WorkspaceId>(4).to_string(),
        now,
    )
    .await;
    let workspace = create_workspace(&host, &caller).await;
    assert_eq!(
        workspace,
        id(10),
        "the old workspace store belongs to another workspace"
    );
    Fixture {
        host,
        caller,
        workspace,
        clock,
        root,
        keys,
    }
}

async fn stored(f: &Fixture, sql: &'static str, args: Vec<SqlValue>) -> Vec<Vec<SqlValue>> {
    let owner = f.host.central(&organization()).await.unwrap();
    owner
        .runtime()
        .inspect_workspace(&f.workspace, Statement { sql, args })
        .await
        .unwrap()
        .rows
}

/// One page as an agent asks for it, or what the agent is told instead.
async fn page(
    f: &Fixture,
    query: m::ListQuery,
    cursor: m::ListCursor,
    limit: u16,
) -> m::WorkspaceReply {
    f.call(
        0,
        m::WorkspaceOperation::List {
            query,
            cursor,
            limit: limit.try_into().unwrap(),
        },
    )
    .await
}

#[tokio::test]
async fn threads_stay_readable_after_the_upgrade_drops_their_creators() {
    let f = upgraded().await;
    let owner = f.host.central(&organization()).await.unwrap();
    let central = |sql: &'static str, args: Vec<SqlValue>| {
        let host = owner.runtime().statement_host();
        async move { host.read(Statement { sql, args }).await.unwrap().rows }
    };
    assert!(
        central(
            "SELECT 1 FROM sqlite_schema WHERE name='access_actor_identities'",
            vec![]
        )
        .await
        .is_empty()
    );
    for n in 0..3 {
        assert!(
            central(
                "SELECT 1 FROM actor_identities WHERE actor_id=?",
                vec![text(creator(n))]
            )
            .await
            .is_empty()
        );
    }
    // Three new threads by the live session stand before the old ones in the list.
    let area = f.area(20).await;
    for n in 0..3 {
        f.thread(21 + n, area.clone()).await;
    }
    let rows = stored(
        &f,
        "SELECT thread_id,title,creator FROM workspace_threads ORDER BY created_position DESC",
        vec![],
    )
    .await;
    assert_eq!(rows.len(), usize::try_from(OLD_THREADS).unwrap() + 3);
    let live = text(created_by(&rows));

    let mut cursor = Some(m::ListCursor::start(m::ListOrder::NewestFirst));
    let mut walked = Vec::new();
    let mut pages = 0;
    while let Some(start) = cursor {
        let reply = page(
            &f,
            m::ListQuery::Threads {
                area_id: None,
                followed_only: false,
            },
            start,
            5,
        )
        .await;
        eprintln!(
            "OBSERVED page {pages}: {}",
            match &reply.result {
                m::WorkspaceResult::Done(m::WorkspaceAnswer::Page { items, .. }) =>
                    format!("{} threads, {} names", items.len(), reply.actors.len()),
                other => format!("{other:?}"),
            }
        );
        let m::WorkspaceResult::Done(m::WorkspaceAnswer::Page { items, next_cursor }) =
            reply.result
        else {
            panic!("page {pages} is lost: {:?}", reply.result);
        };
        let mut names_live = false;
        for item in items {
            let m::ItemView::Thread { thread, .. } = item else {
                panic!("not a thread")
            };
            names_live |= text(&thread.creator) == live;
            walked.push(vec![
                text(&thread.thread_id),
                text(plain(&thread.title)),
                text(&thread.creator),
            ]);
        }
        assert_eq!(
            reply
                .actors
                .iter()
                .map(|view| text(&view.actor_identity_id))
                .collect::<Vec<_>>(),
            if names_live {
                vec![live.clone()]
            } else {
                vec![]
            }
        );
        cursor = next_cursor;
        pages += 1;
    }
    assert_eq!(walked, rows, "the walk differs from the stored threads");

    for n in 0..OLD_THREADS {
        let thread = id::<m::ThreadId>(0xa200 + n);
        let shown = f
            .call(
                0,
                m::WorkspaceOperation::Show {
                    item: m::ItemRef::Thread(thread.clone()),
                },
            )
            .await;
        assert!(
            matches!(&shown.result, m::WorkspaceResult::Done(m::WorkspaceAnswer::Item { item: m::ItemView::Thread { thread: row, .. } }) if row.thread_id == thread && row.creator == creator(n)),
            "{shown:?}"
        );
        assert!(shown.actors.is_empty());
        let posts = page(
            &f,
            m::ListQuery::Posts {
                scope: m::PostScope::Thread { thread_id: thread },
            },
            m::ListCursor::start(m::ListOrder::OldestFirst),
            10,
        )
        .await;
        let m::WorkspaceResult::Done(m::WorkspaceAnswer::Page {
            items,
            next_cursor: None,
        }) = posts.result
        else {
            panic!("the posts are lost: {:?}", posts.result);
        };
        let read = items
            .into_iter()
            .map(|item| match item {
                m::ItemView::Post(post) => (plain(&post.body), post.author),
                other => panic!("not a post: {other:?}"),
            })
            .collect::<Vec<_>>();
        assert_eq!(
            read,
            [
                (format!("Old post {n}.0"), creator(n)),
                (format!("Old post {n}.1"), creator(n + 1))
            ]
        );
        assert!(posts.actors.is_empty());
    }
    f.host.close().await;
}

/// A stored text value as the wire writes it.
fn plain(value: &impl serde::Serialize) -> String {
    let serde_json::Value::String(text) = serde_json::to_value(value).unwrap() else {
        panic!("not a text value")
    };
    text
}

/// The creator of the newest thread, which the live session made.
fn created_by(rows: &[Vec<SqlValue>]) -> String {
    let [first, ..] = rows else {
        panic!("no thread is stored")
    };
    let [_, _, SqlValue::Text(actor)] = first.as_slice() else {
        panic!("creator: {rows:?}")
    };
    actor.clone()
}
