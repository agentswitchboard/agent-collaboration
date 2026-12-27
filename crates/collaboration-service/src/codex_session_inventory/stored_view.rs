//! The stored view: the catalogues of the owner's own Codex and of every account, as one list.
use super::{
    InventoryCursor, ViewPage, classify_source, encode, idle_seconds_since_ms, page,
    repository_identity_for_scope,
};
use crate::response_budget::ResultByteBudget;
use codex_native_integration::{
    MergedThreadCatalogs, RepositoryIdentity, StoredThreadCursor, StoredThreadProvider,
    StoredThreadQuery, StoredThreadRoot, StoredThreadSort, StoredThreadSource, ThreadFolder,
};
use collaboration_protocol::{
    NativeSessionListParams, NativeSessionListResult, NativeSessionScope, NativeSessionSource,
};
use collaboration_runtime::CodexBackendDirectory;
use serde_json::{Value, json};
use sqlx::{Row as _, sqlite::SqliteRow};

pub(super) async fn stored_page(
    servers: &dyn CodexBackendDirectory,
    params: &NativeSessionListParams,
    cursor: Option<InventoryCursor>,
    budget: ResultByteBudget,
) -> Result<NativeSessionListResult, ()> {
    let folders = servers.catalogues().await;
    let accounts_known = folders.is_ok();
    let accounts: Vec<_> = folders
        .unwrap_or_default()
        .into_iter()
        .filter(|folder| folder.account.is_some())
        .map(|folder| folder.codex_home)
        .collect();
    let mut catalogues = MergedThreadCatalogs::open(&servers.shared().codex_home, &accounts)
        .await
        .map_err(|_| ())?;
    let query = StoredThreadQuery {
        root: match &params.scope {
            NativeSessionScope::Any => StoredThreadRoot::Any,
            NativeSessionScope::Cwd { path } => StoredThreadRoot::Cwd(path.clone()),
            NativeSessionScope::Checkout { root } => StoredThreadRoot::Checkout(root.clone()),
            NativeSessionScope::Repo {
                live_roots,
                normalized_origin,
                basename,
                fallback_cwd,
            } => StoredThreadRoot::Repo {
                live_roots: live_roots.clone(),
                normalized_origin: normalized_origin.clone(),
                basename: basename.clone(),
                fallback_cwd: fallback_cwd.clone(),
            },
        },
        provider: StoredThreadProvider::Any,
        source: match params.source {
            NativeSessionSource::All => StoredThreadSource::All,
            NativeSessionSource::Interactive => StoredThreadSource::Interactive,
            NativeSessionSource::Subagents => StoredThreadSource::Subagents,
        },
        sort: StoredThreadSort::Updated,
        page_size: params.page_size as usize,
        cursor: cursor.and_then(|c| {
            c.stored_id.map(|id| StoredThreadCursor {
                sort_value: c.stored_time,
                session_id: id,
            })
        }),
        query: params.query.clone(),
    };
    let read = catalogues.read_page(&query).await;
    let mut incomplete = !accounts_known || catalogues.is_incomplete();
    catalogues.close().await;
    let read = read.map_err(|_| ())?;
    // SQL bounds the scan; repository and emitted source predicates decide. A page
    // may therefore return fewer rows than the page size. It never returns a gap: the
    // cursor advances over every row read, including the ones the predicate rejects.
    let repository_identity = repository_identity_for_scope(&params.scope);
    let mut has_more = read.has_more;
    let mut sessions = Vec::new();
    let mut last = None;
    // Reserve room for the endpoint, timestamp, maximum cursor and the response envelope.
    // The caller's final budget check remains authoritative.
    let page_budget = budget.response_limit_bytes().saturating_sub(4096);
    let mut page_bytes = 0usize;
    for thread in read.threads {
        let session = match stored_session(params, repository_identity.as_ref(), &thread.row) {
            Ok(session) => session,
            Err(()) if thread.folder == ThreadFolder::Owner => return Err(()),
            // A damaged row of an account does not hide the owner's own sessions.
            Err(()) => {
                incomplete = true;
                None
            }
        };
        let Some(session) = session else {
            last = Some(thread.position);
            continue;
        };
        let row_bytes = serde_json::to_vec(&session)
            .map_err(|_| ())?
            .len()
            .saturating_add(1);
        if !sessions.is_empty() && page_bytes.saturating_add(row_bytes) > page_budget {
            has_more = true;
            break;
        }
        // Do not truncate a title or skip an individually oversized first row.
        // The outer envelope guard reports overload if that row cannot fit alone.
        page_bytes = page_bytes.saturating_add(row_bytes);
        sessions.push(session);
        last = Some(thread.position);
    }
    let next = last
        .filter(|_| has_more)
        .map(|last| {
            encode(InventoryCursor {
                stored_time: last.sort_value,
                stored_id: Some(last.session_id),
                ..InventoryCursor::start_of(params)
            })
        })
        .transpose()?;
    page(
        params,
        ViewPage {
            generation: None,
            sessions,
            next,
            incomplete,
        },
    )
}

/// The session a row stands for, or nothing when the request leaves it out.
fn stored_session(
    params: &NativeSessionListParams,
    repository_identity: Option<&RepositoryIdentity>,
    row: &SqliteRow,
) -> Result<Option<Value>, ()> {
    let id: String = row.try_get("id").map_err(|_| ())?;
    let time: Option<i64> = row.try_get("recency_at_ms").map_err(|_| ())?;
    let cwd: String = row.try_get("cwd").map_err(|_| ())?;
    let model: Option<String> = row.try_get("model").map_err(|_| ())?;
    let reasoning_effort: Option<String> = row.try_get("reasoning_effort").map_err(|_| ())?;
    let name: Option<String> = row.try_get("name").map_err(|_| ())?;
    let title: Option<String> = row.try_get("title").map_err(|_| ())?;
    let session_id = collaboration_protocol::SessionId::try_from(id).map_err(|_| ())?;
    let git_branch: Option<String> = row.try_get("git_branch").map_err(|_| ())?;
    let source_value: Option<String> = row.try_get("source").map_err(|_| ())?;
    let thread_source: Option<String> = row.try_get("thread_source").map_err(|_| ())?;
    let first_user_message: Option<String> = row.try_get("first_user_message").map_err(|_| ())?;
    let source = classify_source(source_value.as_deref(), thread_source.as_deref());
    let git_origin_url: Option<String> = row.try_get("git_origin_url").map_err(|_| ())?;
    // SQL source eligibility is broader for some stored tags and mixed-case values.
    // Keep replies consistent with the classification emitted by both inventory views.
    if params.source != NativeSessionSource::All && source != params.source {
        return Ok(None);
    }
    if !params.include_empty_sessions && first_user_message.as_deref().is_none_or(str::is_empty) {
        return Ok(None);
    }
    if let Some(identity) = repository_identity
        && !codex_native_integration::repository_contains_session(
            identity,
            git_origin_url.as_deref(),
            &codex_native_integration::normalize_path(std::path::Path::new(&cwd)),
        )
    {
        return Ok(None);
    }
    let updated = time
        .and_then(chrono::DateTime::from_timestamp_millis)
        .ok_or(())?
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let idle_seconds = idle_seconds_since_ms(time.ok_or(())?);
    let session = json!({"target":{"endpoint":params.endpoint,"sessionId":session_id},"name":name,"title":title.unwrap_or_default(),"source":source,"gitBranch":git_branch,"workingDirectory":cwd,"observation":{"kind":"stored","updatedAt":updated},"model":model,"reasoningEffort":reasoning_effort,"idleSeconds":idle_seconds});
    Ok(Some(session))
}
