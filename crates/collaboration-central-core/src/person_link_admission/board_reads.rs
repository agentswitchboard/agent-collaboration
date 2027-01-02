//! A signed-in person reads one workspace's Board: its threads with their
//! summaries, and one thread's posts (`workspaces-boards-and-nudge/DEL-BN-1`).
//! The caller has already been admitted to the workspace's `viewWorkspace`;
//! these reads only page the owning workspace store.
use super::board_reply_budget::fit_page;
use crate::WorkspaceRuntime;
use central_link_protocol::{
    CorrelationId,
    person_link_rpc::{
        BoardPostOrder, BoardThreadCursor, ListThreadPosts, ListThreadPostsRpc,
        ListWorkspaceThreads, ListWorkspaceThreadsRpc, PersonBoardPost, PersonBoardPostPage,
        PersonBoardThreadPage, PersonBoardThreadState, PersonBoardThreadSummary, PersonSeatedActor,
    },
};
use central_storage::{ReadOutcome, SafeInteger, SqlValue, Statement, StoreFailure};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{
    CentralStore, WorkspaceStores,
    stored_values::{column, json, string},
    workspace_decode_error::corrupt,
};
use std::collections::{BTreeMap, BTreeSet};
use workspace_ids::{ActorIdentityId, PostId, ThreadId};
use workspace_model::{Addressee, PostText, ResourceName};

const LIST_THREADS_FIRST_PAGE_SQL: &str = include_str!("list_threads_first_page.sql");
const LIST_THREADS_AFTER_CURSOR_SQL: &str = include_str!("list_threads_after_cursor.sql");

const THREAD_EXISTS_SQL: &str = "SELECT thread_id FROM workspace_threads WHERE thread_id = ?1";

const POSTS_ASCENDING_FIRST_PAGE_SQL: &str = "\
SELECT post_id, author, body, addressees, created_at FROM workspace_posts \
WHERE thread_id = ?1 ORDER BY post_id ASC LIMIT ?2";

const POSTS_ASCENDING_AFTER_CURSOR_SQL: &str = "\
SELECT post_id, author, body, addressees, created_at FROM workspace_posts \
WHERE thread_id = ?1 AND post_id > ?2 ORDER BY post_id ASC LIMIT ?3";

const POSTS_DESCENDING_FIRST_PAGE_SQL: &str = "\
SELECT post_id, author, body, addressees, created_at FROM workspace_posts \
WHERE thread_id = ?1 ORDER BY post_id DESC LIMIT ?2";

const POSTS_DESCENDING_AFTER_CURSOR_SQL: &str = "\
SELECT post_id, author, body, addressees, created_at FROM workspace_posts \
WHERE thread_id = ?1 AND post_id < ?2 ORDER BY post_id DESC LIMIT ?3";

pub(super) fn text(value: impl ToString) -> SqlValue {
    SqlValue::Text(value.to_string())
}

pub(super) fn integer(value: i64) -> Result<SqlValue, StoreFailure> {
    SafeInteger::new(value)
        .map(SqlValue::Integer)
        .map_err(|_| corrupt("page limit"))
}

/// The milliseconds of a stored RFC 3339 timestamp.
pub(super) fn stored_millis(value: &str, field: &str) -> Result<i64, StoreFailure> {
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|at| at.timestamp_millis())
        .map_err(|_| corrupt(field))
}

pub(super) fn parsed<T: std::str::FromStr>(
    rows: &ReadOutcome,
    row: &[SqlValue],
    name: &str,
    field: &str,
) -> Result<T, StoreFailure> {
    string(rows, row, name)?.parse().map_err(|_| corrupt(field))
}

fn optional_string<'a>(
    rows: &ReadOutcome,
    row: &'a [SqlValue],
    name: &str,
) -> Result<Option<&'a str>, StoreFailure> {
    match column(rows, row, name)? {
        SqlValue::Null => Ok(None),
        SqlValue::Text(value) => Ok(Some(value)),
        _ => Err(corrupt(name)),
    }
}

/// One stored thread row before its seated actors are described.
struct StoredThread {
    thread_id: ThreadId,
    title: ResourceName,
    state: PersonBoardThreadState,
    post_count: u32,
    last_activity_at_ms: i64,
    last_post_at_ms: Option<i64>,
    last_post_preview: Option<String>,
    seated: Vec<ActorIdentityId>,
}

fn decode_thread(rows: &ReadOutcome, row: &[SqlValue]) -> Result<StoredThread, StoreFailure> {
    let state = match string(rows, row, "state")? {
        "open" => PersonBoardThreadState::Active,
        "resolved" => PersonBoardThreadState::Archived,
        _ => return Err(corrupt("workspace_threads.state")),
    };
    let post_count = match column(rows, row, "post_count")? {
        SqlValue::Integer(count) => {
            u32::try_from(count.get()).map_err(|_| corrupt("workspace_threads.post_count"))?
        }
        _ => return Err(corrupt("workspace_threads.post_count")),
    };
    let last_activity_at_ms = match column(rows, row, "last_activity_at_ms")? {
        SqlValue::Integer(value) => value.get(),
        _ => return Err(corrupt("workspace_threads.last_activity_at_ms")),
    };
    let last_post_at_ms = optional_string(rows, row, "last_post_at")?
        .map(|at| stored_millis(at, "workspace_threads.last_post_at"))
        .transpose()?;
    let last_post_preview = optional_string(rows, row, "last_post_preview")?.map(str::to_owned);
    if last_post_at_ms.is_some() != (post_count > 0)
        || last_post_preview.is_some() != (post_count > 0)
    {
        return Err(corrupt("workspace_threads.post_count"));
    }
    Ok(StoredThread {
        last_activity_at_ms,
        thread_id: parsed(rows, row, "thread_id", "workspace_threads.thread_id")?,
        title: string(rows, row, "title")?
            .to_owned()
            .try_into()
            .map_err(|_| corrupt("workspace_threads.title"))?,
        state,
        post_count,
        last_post_at_ms,
        last_post_preview,
        seated: json(
            string(rows, row, "seated")?,
            "workspace_thread_members.actor_identity_id",
        )?,
    })
}

/// One stored post row before its author is described.
struct StoredPost {
    post_id: PostId,
    author: ActorIdentityId,
    body: PostText,
    addressees: Vec<ActorIdentityId>,
    created_at_ms: i64,
}

/// A post names actors directly or through a project or deliverable role;
/// a person's page carries the actors it names directly.
fn decode_post(rows: &ReadOutcome, row: &[SqlValue]) -> Result<StoredPost, StoreFailure> {
    let addressees: Vec<Addressee> = json(
        string(rows, row, "addressees")?,
        "workspace_posts.addressees",
    )?;
    Ok(StoredPost {
        post_id: parsed(rows, row, "post_id", "workspace_posts.post_id")?,
        author: parsed(rows, row, "author", "workspace_posts.author")?,
        body: string(rows, row, "body")?
            .to_owned()
            .try_into()
            .map_err(|_| corrupt("workspace_posts.body"))?,
        addressees: addressees
            .into_iter()
            .filter_map(|addressee| match addressee {
                Addressee::Actor { actor_identity_id } => Some(actor_identity_id),
                Addressee::ProjectRole { .. } | Addressee::DeliverableRole { .. } => None,
            })
            .collect(),
        created_at_ms: stored_millis(
            string(rows, row, "created_at")?,
            "workspace_posts.created_at",
        )?,
    })
}

fn by_actor(actors: Vec<PersonSeatedActor>) -> BTreeMap<ActorIdentityId, PersonSeatedActor> {
    actors
        .into_iter()
        .map(|actor| (actor.actor_id.clone(), actor))
        .collect()
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(super) async fn read_person_thread_page(
        &self,
        request: ListWorkspaceThreads,
        correlation: &CorrelationId,
        target: &OrganizationId,
    ) -> Result<PersonBoardThreadPage, StoreFailure> {
        let limit = request.limit.get();
        let fetch = integer(i64::from(limit) + 1)?;
        let statement = match request.after {
            None => Statement {
                sql: LIST_THREADS_FIRST_PAGE_SQL,
                args: vec![fetch],
            },
            Some(cursor) => Statement {
                sql: LIST_THREADS_AFTER_CURSOR_SQL,
                args: vec![
                    integer(cursor.last_activity_at_ms)?,
                    text(cursor.thread_id),
                    fetch,
                ],
            },
        };
        let rows = self
            .execution
            .read_workspace(&request.workspace_id, statement)
            .await?;
        let mut threads = {
            let mut skipped = fleet_runtime_ports::SkippedStoredRows::default();
            let items =
                skipped.display_rows(&rows, "thread_id", |row| decode_thread(&rows, row))?;
            if skipped.count() > 0 {
                self.execution
                    .observe(fleet_contracts::CentralObservation::UnreadableStoredRows {
                        list: fleet_contracts::StoredList::Threads,
                        skipped,
                    });
            }
            items
        };
        let more = threads.len() > usize::from(limit);
        threads.truncate(usize::from(limit));
        let actors = by_actor(
            self.person_board_actors(
                &request.workspace_id,
                threads.iter().flat_map(|thread| thread.seated.clone()),
            )
            .await?,
        );
        let summaries = threads
            .into_iter()
            .map(|thread| {
                Ok(PersonBoardThreadSummary {
                    workspace_id: request.workspace_id.clone(),
                    seated_actors: thread
                        .seated
                        .iter()
                        .map(|id| actors.get(id).cloned())
                        .collect::<Option<Vec<_>>>()
                        .ok_or_else(|| corrupt("workspace_thread_members.actor_identity_id"))?,
                    thread_id: thread.thread_id,
                    title: thread.title,
                    state: thread.state,
                    post_count: thread.post_count,
                    last_activity_at_ms: thread.last_activity_at_ms,
                    last_post_at_ms: thread.last_post_at_ms,
                    last_post_preview: thread.last_post_preview,
                })
            })
            .collect::<Result<Vec<_>, StoreFailure>>()?;
        fit_page::<ListWorkspaceThreadsRpc, _>(
            correlation,
            target,
            summaries,
            more,
            |threads, more| PersonBoardThreadPage {
                next: more
                    .then(|| {
                        threads.last().map(|thread| BoardThreadCursor {
                            thread_id: thread.thread_id.clone(),
                            last_activity_at_ms: thread.last_activity_at_ms,
                        })
                    })
                    .flatten(),
                threads,
            },
        )
    }

    /// A thread that is not in the workspace pages nothing.
    pub(super) async fn read_person_post_page(
        &self,
        request: ListThreadPosts,
        correlation: &CorrelationId,
        target: &OrganizationId,
    ) -> Result<PersonBoardPostPage, StoreFailure> {
        let workspace = &request.workspace_id;
        let exists = self
            .execution
            .read_workspace(
                workspace,
                Statement {
                    sql: THREAD_EXISTS_SQL,
                    args: vec![text(&request.thread_id)],
                },
            )
            .await?;
        if exists.rows.is_empty() {
            return Ok(PersonBoardPostPage {
                posts: Vec::new(),
                actors: Vec::new(),
                next_cursor: None,
            });
        }
        let limit = request.limit.get();
        let thread = text(&request.thread_id);
        let fetch = integer(i64::from(limit) + 1)?;
        let statement = match (request.order.unwrap_or_default(), request.cursor.as_ref()) {
            (BoardPostOrder::Ascending, None) => Statement {
                sql: POSTS_ASCENDING_FIRST_PAGE_SQL,
                args: vec![thread, fetch],
            },
            (BoardPostOrder::Descending, None) => Statement {
                sql: POSTS_DESCENDING_FIRST_PAGE_SQL,
                args: vec![thread, fetch],
            },
            (BoardPostOrder::Ascending, Some(cursor)) => Statement {
                sql: POSTS_ASCENDING_AFTER_CURSOR_SQL,
                args: vec![thread, text(cursor), fetch],
            },
            (BoardPostOrder::Descending, Some(cursor)) => Statement {
                sql: POSTS_DESCENDING_AFTER_CURSOR_SQL,
                args: vec![thread, text(cursor), fetch],
            },
        };
        let rows = self.execution.read_workspace(workspace, statement).await?;
        let mut stored = {
            let mut skipped = fleet_runtime_ports::SkippedStoredRows::default();
            let items = skipped.display_rows(&rows, "post_id", |row| decode_post(&rows, row))?;
            if skipped.count() > 0 {
                self.execution
                    .observe(fleet_contracts::CentralObservation::UnreadableStoredRows {
                        list: fleet_contracts::StoredList::Posts,
                        skipped,
                    });
            }
            items
        };
        let more = stored.len() > usize::from(limit);
        stored.truncate(usize::from(limit));
        let actors = self
            .person_board_actors(
                workspace,
                stored.iter().flat_map(|post| {
                    std::iter::once(post.author.clone()).chain(post.addressees.iter().cloned())
                }),
            )
            .await?;
        let identities = by_actor(actors.clone());
        let posts = stored
            .into_iter()
            .map(|post| {
                Ok(PersonBoardPost {
                    workspace_id: workspace.clone(),
                    thread_id: request.thread_id.clone(),
                    author_identity: identities
                        .get(&post.author)
                        .map(|actor| actor.identity.clone())
                        .ok_or_else(|| corrupt("workspace_posts.author"))?,
                    post_id: post.post_id,
                    author_actor_id: post.author,
                    body: post.body,
                    addressees: post.addressees,
                    created_at_ms: post.created_at_ms,
                })
            })
            .collect::<Result<Vec<_>, StoreFailure>>()?;
        fit_page::<ListThreadPostsRpc, _>(correlation, target, posts, more, |posts, more| {
            let named: BTreeSet<&ActorIdentityId> = posts
                .iter()
                .flat_map(|post| std::iter::once(&post.author_actor_id).chain(&post.addressees))
                .collect();
            PersonBoardPostPage {
                actors: actors
                    .iter()
                    .filter(|actor| named.contains(&actor.actor_id))
                    .cloned()
                    .collect(),
                next_cursor: more
                    .then(|| posts.last().map(|post| post.post_id.clone()))
                    .flatten(),
                posts,
            }
        })
    }
}

#[cfg(test)]
#[path = "board_reads_test.rs"]
mod tests;
