//! A signed-in person's Board inbox (`workspaces-boards-and-nudge/DEL-BN-1`):
//! posts by others that name the person, directly or through a project or
//! deliverable role they hold now, newest `postId` first. A post is `read`
//! when the person's inbox mark or that thread's mark already covers it. A
//! person who has never written on any Board has no actor yet and an empty
//! inbox.
use super::board_reads::{integer, optional_text, parsed, stored_millis, text};
use super::board_reply_budget::fit_page;
use central_link_protocol::person_link_rpc::PersonBoardIdentity;
use central_link_protocol::{
    CorrelationId,
    person_link_rpc::{FetchPersonInboxRpc, PersonInboxItem, PersonInboxPage},
};
use central_storage::{ReadOutcome, SqlValue, Statement, StoreFailure};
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

const INBOX_SQL: &str = "\
SELECT p.post_id, p.thread_id, p.author, p.body, p.created_at, \
  (SELECT c.position FROM workspace_changes c WHERE c.item_kind = 'post' \
     AND c.item_id = p.post_id AND c.change_kind = 'posted' ORDER BY c.position LIMIT 1) AS position, \
  COALESCE((SELECT m.through_position FROM workspace_read_marks m \
     WHERE m.actor_identity_id = ?1 AND json_extract(m.scope, '$.kind') = 'inbox'), 0) AS inbox_mark, \
  COALESCE((SELECT m.through_position FROM workspace_read_marks m \
     WHERE m.actor_identity_id = ?1 AND json_extract(m.scope, '$.kind') = 'thread' \
     AND json_extract(m.scope, '$.thread_id') = p.thread_id), 0) AS thread_mark \
FROM workspace_posts p \
WHERE (?2 IS NULL OR p.post_id < ?2) AND p.author <> ?1 \
  AND EXISTS (SELECT 1 FROM json_each(p.addressees) a WHERE \
    (json_extract(a.value, '$.kind') = 'actor' AND json_extract(a.value, '$.actorIdentityId') = ?1) \
    OR (json_extract(a.value, '$.kind') = 'projectRole' AND EXISTS (SELECT 1 FROM workspace_project_roles r \
      WHERE r.project_id = json_extract(a.value, '$.projectId') AND r.role = json_extract(a.value, '$.role') \
      AND r.holder = ?1 AND r.ended_at IS NULL)) \
    OR (json_extract(a.value, '$.kind') = 'deliverableRole' AND EXISTS (SELECT 1 FROM workspace_deliverable_roles r \
      WHERE r.deliverable_id = json_extract(a.value, '$.deliverableId') AND r.role = json_extract(a.value, '$.role') \
      AND r.holder = ?1 AND r.ended_at IS NULL))) \
ORDER BY p.post_id DESC \
LIMIT ?3";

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

fn decode_inbox_post(
    workspace_id: &WorkspaceId,
    rows: &ReadOutcome,
    row: &[SqlValue],
) -> Result<StoredInboxPost, StoreFailure> {
    let position = stored_integer(rows, row, "position")?;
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
    for workspace in &workspaces {
        let rows = execution
            .read_workspace(
                workspace,
                Statement {
                    sql: INBOX_SQL,
                    args: vec![
                        text(&actor),
                        optional_text(after.as_ref()),
                        integer(i64::from(limit) + 1)?,
                    ],
                },
            )
            .await?;
        walks.push(
            rows.rows
                .iter()
                .map(|row| decode_inbox_post(workspace, &rows, row))
                .collect::<Result<Vec<_>, _>>()?,
        );
    }
    let (posts, more) = merge_newest_first(walks, |post| &post.post_id, usize::from(limit));
    let author_ids = posts
        .iter()
        .map(|post| post.author.clone())
        .collect::<Vec<_>>();
    let identities = access.display_actor_records(&author_ids).await?;
    let items = posts
        .into_iter()
        .map(|post| {
            Ok(PersonInboxItem {
                author_identity: identities
                    .get(&post.author)
                    .map(inbox_identity)
                    .ok_or_else(|| corrupt("workspace_posts.author"))?,
                workspace_id: post.workspace_id,
                thread_id: post.thread_id,
                post_id: post.post_id,
                author_actor_id: post.author,
                body: post.body,
                created_at_ms: post.created_at_ms,
                read: post.read,
            })
        })
        .collect::<Result<Vec<_>, StoreFailure>>()?;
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
        DisplayActorRecord::Unknown => PersonBoardIdentity::Unknown {},
    }
}

#[cfg(test)]
#[path = "board_inbox_test.rs"]
mod tests;
