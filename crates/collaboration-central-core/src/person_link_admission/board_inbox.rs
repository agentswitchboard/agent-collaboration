//! A signed-in person's Board inbox (`workspaces-boards-and-nudge/DEL-BN-1`):
//! posts by others that name the person, directly or through a project or
//! deliverable role they hold now, newest `postId` first. A post is `read`
//! when the person's inbox mark or that thread's mark already covers it. A
//! person who has never written on any Board has no actor yet and an empty
//! inbox.
use super::board_reads::{integer, parsed, stored_millis, text};
use super::board_reply_budget::fit_page;
use crate::display_actors::DisplayFailures;
use central_link_protocol::person_link_rpc::PersonBoardIdentity;
use central_link_protocol::{
    CorrelationId,
    person_link_rpc::{FetchPersonInboxRpc, PersonInboxItem, PersonInboxPage},
};
use central_storage::{ReadOutcome, SqlValue, Statement, StoreFailure};
use fleet_contracts::ActorDisplaySurface;
use fleet_identity_protocol::OrganizationId;
use fleet_runtime::FleetRuntime;
use fleet_runtime_ports::{
    CentralStore, WorkspaceStores,
    stored_values::{column, string},
    workspace_decode_error::corrupt,
};
use fleet_workspace_access::DisplayActorRecord;
use workspace_ids::{ActorIdentityId, PostId, ThreadId, WorkspaceId};
use workspace_model::{Identity, PostText};

// Seek one eligible post at a time in each target's descending index range.
// Once a target has supplied a full page plus lookahead, every remaining post
// has that many newer distinct posts ahead of it, regardless of overlap.
macro_rules! inbox_page {
    ($predicate:literal, $limit:literal) => {
        concat!(
            "WITH RECURSIVE active_targets(target_kind, target_id, target_role) AS (
                SELECT 'actor', ?1, ''
                UNION
                SELECT 'projectRole', r.project_id, r.role
                FROM workspace_project_roles r
                WHERE r.holder = ?1 AND r.ended_at IS NULL
                UNION
                SELECT 'deliverableRole', r.deliverable_id, r.role
                FROM workspace_deliverable_roles r
                WHERE r.holder = ?1 AND r.ended_at IS NULL
            ),
            target_walks(target_kind, target_id, target_role, post_id, remaining) AS (
                SELECT t.target_kind, t.target_id, t.target_role,
                       (SELECT a.post_id FROM workspace_post_addressees a
                        CROSS JOIN workspace_posts p ON p.post_id = a.post_id
                        WHERE a.target_kind = t.target_kind
                          AND a.target_id = t.target_id
                          AND a.target_role = t.target_role
                          AND p.author <> ?1 ", $predicate, "
                        ORDER BY a.post_id DESC LIMIT 1),
                       ", $limit, " - 1
                FROM active_targets t WHERE ", $limit, " > 0
                UNION ALL
                SELECT w.target_kind, w.target_id, w.target_role,
                       (SELECT a.post_id FROM workspace_post_addressees a
                        CROSS JOIN workspace_posts p ON p.post_id = a.post_id
                        WHERE a.target_kind = w.target_kind
                          AND a.target_id = w.target_id
                          AND a.target_role = w.target_role
                          AND a.post_id < w.post_id
                          AND p.author <> ?1
                        ORDER BY a.post_id DESC LIMIT 1),
                       w.remaining - 1
                FROM target_walks w WHERE w.post_id IS NOT NULL AND w.remaining > 0
            ),
            candidate_posts(post_id) AS (
                SELECT DISTINCT post_id FROM target_walks WHERE post_id IS NOT NULL
            ) ",
            r#"SELECT * FROM (
              SELECT 'post' AS row_kind, p.post_id, p.thread_id, p.author, p.body, p.created_at,
                p.created_position AS position,
                COALESCE((SELECT m.through_position FROM workspace_read_marks m
                   WHERE m.actor_identity_id = ?1 AND m.scope = '{"kind":"inbox"}'), 0) AS inbox_mark,
                COALESCE((SELECT m.through_position FROM workspace_read_marks m
                   WHERE m.actor_identity_id = ?1
                     AND m.scope = json_object('kind', 'thread', 'thread_id', p.thread_id)), 0) AS thread_mark
              FROM candidate_posts c CROSS JOIN workspace_posts p ON p.post_id = c.post_id
              ORDER BY p.post_id DESC LIMIT "#,
            $limit,
            r#")
            UNION ALL
            SELECT 'malformedMark', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL
            FROM (
              SELECT 1 FROM workspace_read_marks m
              WHERE m.actor_identity_id = ?1
                AND m.scope <> '{"kind":"inbox"}'
                AND m.scope NOT LIKE '{"kind":"thread","thread_id":"%"}'
              LIMIT 1
            )"#
        )
    };
}

const INBOX_FIRST_PAGE_SQL: &str = inbox_page!("", "?2");
const INBOX_AFTER_CURSOR_SQL: &str = inbox_page!("AND a.post_id < ?2", "?3");

/// One addressed post before its author is described.
struct StoredInboxPost {
    workspace_id: WorkspaceId,
    thread_id: ThreadId,
    post_id: PostId,
    author: ActorIdentityId,
    body: PostText,
    created_at_ms: i64,
    read: bool,
}

fn stored_integer(rows: &ReadOutcome, row: &[SqlValue], name: &str) -> Result<i64, StoreFailure> {
    match column(rows, row, name)? {
        SqlValue::Integer(value) => Ok(value.get()),
        _ => Err(corrupt(name)),
    }
}

fn decode_inbox_rows(
    skipped: &mut fleet_runtime_ports::SkippedStoredRows,
    workspace_id: &WorkspaceId,
    rows: &ReadOutcome,
) -> Result<Vec<StoredInboxPost>, StoreFailure> {
    let mut posts = Vec::new();
    for row in &rows.rows {
        match string(rows, row, "row_kind")? {
            "post" => {
                if let Some(post) = skipped.readable(
                    string(rows, row, "post_id").unwrap_or("-"),
                    decode_inbox_post(workspace_id, rows, row),
                )? {
                    posts.push(post);
                }
            }
            "malformedMark" => return Err(corrupt("workspace_read_marks.scope")),
            _ => return Err(corrupt("row_kind")),
        }
    }
    Ok(posts)
}

fn decode_inbox_post(
    workspace_id: &WorkspaceId,
    rows: &ReadOutcome,
    row: &[SqlValue],
) -> Result<StoredInboxPost, StoreFailure> {
    let position = stored_integer(rows, row, "position")?;
    if position <= 0 {
        return Err(corrupt("workspace_posts.created_position"));
    }
    let marked =
        stored_integer(rows, row, "inbox_mark")?.max(stored_integer(rows, row, "thread_mark")?);
    Ok(StoredInboxPost {
        workspace_id: workspace_id.clone(),
        thread_id: parsed(rows, row, "thread_id", "workspace_posts.thread_id")?,
        post_id: parsed(rows, row, "post_id", "workspace_posts.post_id")?,
        author: parsed(rows, row, "author", "workspace_posts.author")?,
        body: string(rows, row, "body")?
            .to_owned()
            .try_into()
            .map_err(|_| corrupt("workspace_posts.body"))?,
        created_at_ms: stored_millis(
            string(rows, row, "created_at")?,
            "workspace_posts.created_at",
        )?,
        read: position <= marked,
    })
}

/// Merge each workspace's newest-first walk into one, newest `postId` first,
/// and keep `limit`; the bool says more addressed posts follow the kept ones.
fn merge_newest_first<T>(
    walks: Vec<Vec<T>>,
    post_id: impl Fn(&T) -> &PostId,
    limit: usize,
) -> (Vec<T>, bool) {
    let mut merged: Vec<T> = walks.into_iter().flatten().collect();
    merged.sort_by(|left, right| post_id(right).cmp(post_id(left)));
    let more = merged.len() > limit;
    merged.truncate(limit);
    (merged, more)
}

/// Only the admitted workspaces and the read store are needed. Inbox authors have no liveness.
pub(super) async fn read_person_inbox_page<Host: CentralStore, Stores: WorkspaceStores>(
    execution: &FleetRuntime<Host, Stores>,
    person: &workspace_ids::PersonId,
    workspaces: Vec<WorkspaceId>,
    after: Option<PostId>,
    limit: u16,
    correlation: &CorrelationId,
    target: &OrganizationId,
) -> Result<PersonInboxPage, StoreFailure> {
    let access = fleet_workspace_access::WorkspaceAccess::new(execution);
    let Some(actor) = access
        .read_existing_identity_actor(&Identity::Person {
            person_id: person.clone(),
        })
        .await?
    else {
        return Ok(PersonInboxPage {
            items: Vec::new(),
            next: None,
        });
    };
    let mut walks = Vec::with_capacity(workspaces.len());
    let fetch = integer(i64::from(limit) + 1)?;
    let mut skipped = fleet_runtime_ports::SkippedStoredRows::default();
    for workspace in &workspaces {
        let statement = match &after {
            None => Statement {
                sql: INBOX_FIRST_PAGE_SQL,
                args: vec![text(&actor), fetch.clone()],
            },
            Some(cursor) => Statement {
                sql: INBOX_AFTER_CURSOR_SQL,
                args: vec![text(&actor), text(cursor), fetch.clone()],
            },
        };
        let rows = execution.read_workspace(workspace, statement).await?;
        walks.push(decode_inbox_rows(&mut skipped, workspace, &rows)?);
    }
    if skipped.count() > 0 {
        execution.observe(fleet_contracts::CentralObservation::UnreadableStoredRows {
            list: fleet_contracts::StoredList::Inbox,
            skipped,
        });
    }
    let (posts, more) = merge_newest_first(walks, |post| &post.post_id, usize::from(limit));
    let author_ids = posts
        .iter()
        .map(|post| post.author.clone())
        .collect::<Vec<_>>();
    let mut failures = DisplayFailures::default();
    let identities =
        failures.identities(&author_ids, access.display_actor_records(&author_ids).await)?;
    let workspace = posts
        .first()
        .map(|post| &post.workspace_id)
        .filter(|first| posts.iter().all(|post| &post.workspace_id == *first));
    failures.report(
        execution.organization(),
        workspace,
        ActorDisplaySurface::WebInbox,
        |event| execution.observe(event),
    );
    let items = posts
        .into_iter()
        .map(|post| PersonInboxItem {
            author_identity: identities
                .get(&post.author)
                .map_or(PersonBoardIdentity::Unknown {}, inbox_identity),
            workspace_id: post.workspace_id,
            thread_id: post.thread_id,
            post_id: post.post_id,
            author_actor_id: post.author,
            body: post.body,
            created_at_ms: post.created_at_ms,
            read: post.read,
        })
        .collect();
    fit_page::<FetchPersonInboxRpc, _>(correlation, target, items, more, |items, more| {
        PersonInboxPage {
            next: more
                .then(|| items.last().map(|item| item.post_id.clone()))
                .flatten(),
            items,
        }
    })
}

fn inbox_identity(record: &DisplayActorRecord) -> PersonBoardIdentity {
    match record {
        DisplayActorRecord::AgentSession { session, .. } => PersonBoardIdentity::AgentSession {
            session: session.clone(),
        },
        DisplayActorRecord::Person { person_id } => PersonBoardIdentity::Person {
            person_id: person_id.clone(),
        },
        DisplayActorRecord::Unknown(_) => PersonBoardIdentity::Unknown {},
    }
}

#[cfg(test)]
#[path = "board_inbox_test.rs"]
mod tests;
