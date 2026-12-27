//! The loaded and active views. They ask each running server: the owner's own first, then
//! those of the accounts in the order of their ids. A page holds the threads of one server.
use super::{
    InventoryCursor, ViewPage, classify_source, encode, idle_seconds_since_ms, page,
    repository_identity_for_scope,
};
use crate::inventory_failures::{INVALID_INVENTORY_PARAMETERS, NativeSessionFailureKind};
use crate::inventory_failures::{NativeSessionFailure, NativeSessionStage};
use codex_native_integration::{NativeConnectionError, NativeOperation, NativeProtocolConnection};
use collaboration_protocol::{
    CodexGeneration, NativeSessionListParams, NativeSessionListResult, NativeSessionScope,
    NativeSessionSource, NativeSessionView,
};
use collaboration_runtime::{CodexBackendDirectory, NativeAdmission};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

const THREAD_TURN_PAGE_SIZE: u32 = 1;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadTurnsPage {
    data: Vec<ThreadTurn>,
}

#[derive(Deserialize)]
struct ThreadTurn {
    #[serde(default)]
    items: Vec<ThreadTurnItem>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum ThreadTurnItem {
    UserMessage,
    #[serde(other)]
    Other,
}

fn runtime_scope_matches(scope: &NativeSessionScope, thread: &Value) -> bool {
    let Some(cwd) = thread.get("cwd").and_then(Value::as_str) else {
        return false;
    };
    let candidate = std::path::Path::new(cwd);
    let exact = |path: &std::path::Path| {
        codex_native_integration::path_sql_values(candidate)
            .iter()
            .any(|value| codex_native_integration::path_sql_values(path).contains(value))
    };
    let child = |root: &std::path::Path| {
        codex_native_integration::path_sql_values(candidate)
            .iter()
            .any(|candidate| {
                codex_native_integration::path_sql_values(root)
                    .iter()
                    .any(|root| {
                        candidate == root
                            || candidate
                                .strip_prefix(root)
                                .is_some_and(|suffix| suffix.starts_with('/'))
                    })
            })
    };
    match scope {
        NativeSessionScope::Any => true,
        NativeSessionScope::Cwd { path } => exact(path),
        NativeSessionScope::Checkout { root } => child(root),
        // The loaded and stored views must answer `--repo` the same way, so both call
        // the catalog's canonical predicate rather than a second reading of it.
        NativeSessionScope::Repo { .. } => {
            repository_identity_for_scope(scope).is_some_and(|identity| {
                codex_native_integration::repository_contains_session(
                    &identity,
                    thread.pointer("/gitInfo/originUrl").and_then(Value::as_str),
                    candidate,
                )
            })
        }
    }
}

/// The native `Thread.updatedAt` is a Unix timestamp in seconds.
fn idle_seconds_from_thread(thread: &Value) -> u64 {
    thread
        .get("updatedAt")
        .and_then(Value::as_i64)
        .map_or(0, |seconds| {
            idle_seconds_since_ms(seconds.saturating_mul(1000))
        })
}

/// The identifier of the turn a busy session is running, when the runtime names one.
///
/// `ActiveThreadStatus` in `codex_app_server_protocol.v2.schemas.json` carries only
/// `type` and `activeFlags`, so an active thread reports no turn id today; a turn id
/// would require loading turns, which this read-only listing must not do.
fn active_turn_id(status: &Value) -> Option<&str> {
    if status.get("type").and_then(Value::as_str) != Some("active") {
        return None;
    }
    status
        .get("turnId")
        .or_else(|| status.pointer("/turn/id"))
        .and_then(Value::as_str)
}

fn unavailable() -> NativeSessionFailure {
    NativeSessionFailure::refused(
        NativeSessionFailureKind::Unavailable,
        NativeSessionStage::Discovery,
    )
}

fn invalid_cursor() -> NativeSessionFailure {
    NativeSessionFailure::InvalidRequest(INVALID_INVENTORY_PARAMETERS)
}

/// The accounts in the order in which their servers are listed.
struct ListedAccounts<'a> {
    servers: &'a dyn CodexBackendDirectory,
    accounts: Vec<Uuid>,
}

impl<'a> ListedAccounts<'a> {
    /// The accounts, and whether they could be read.
    async fn read(servers: &'a dyn CodexBackendDirectory) -> (Self, bool) {
        let catalogues = servers.catalogues().await;
        let known = catalogues.is_ok();
        let catalogues = catalogues.unwrap_or_default().into_iter();
        let mut accounts: Vec<Uuid> = catalogues.filter_map(|folder| folder.account).collect();
        accounts.sort_unstable();
        (Self { servers, accounts }, known)
    }

    /// The first of these accounts whose server runs. A stopped one has no thread loaded.
    fn first_running(&self, may_be: impl Fn(Uuid) -> bool) -> Option<(Uuid, NativeAdmission)> {
        self.accounts
            .iter()
            .filter(|account| may_be(**account))
            .find_map(|account| {
                let server = self.servers.running_account(*account).ok()?;
                Some((*account, server.gate.acquire().ok()?))
            })
    }
}

/// One page of one server. Every page names the generation of the endpoint, which is that of
/// the owner's own server. The cursor also holds the one of the server that it reads.
pub(super) async fn loaded_page(
    servers: &dyn CodexBackendDirectory,
    params: &NativeSessionListParams,
    cursor: Option<InventoryCursor>,
) -> Result<NativeSessionListResult, NativeSessionFailure> {
    let endpoint = servers.shared().gate.acquire().map_err(|_| unavailable())?;
    if endpoint.schemas().is_none() {
        return Err(NativeSessionFailure::refused(
            NativeSessionFailureKind::UnsupportedCapability,
            NativeSessionStage::Discovery,
        ));
    }
    if cursor.as_ref().is_some_and(|cursor| {
        let started = cursor.native_cursor.is_some() == cursor.generation.is_some();
        !started
            || (cursor.account.is_none() && cursor.native_cursor.is_none())
            || cursor
                .expires_at
                .is_none_or(|end| end <= chrono::Utc::now().timestamp())
            || cursor.stored_id.is_some()
            || cursor.stored_time.is_some()
    }) {
        return Err(invalid_cursor());
    }
    let (accounts, accounts_known) = ListedAccounts::read(servers).await;
    let mut incomplete = !accounts_known;
    let mut native_cursor = cursor
        .as_ref()
        .and_then(|cursor| cursor.native_cursor.clone());
    let read_generation = cursor.as_ref().and_then(|cursor| cursor.generation.clone());
    let mut reading = match cursor.and_then(|cursor| cursor.account) {
        None => Some((None, endpoint.clone())),
        Some(account) if native_cursor.is_none() => accounts
            .first_running(|other| other >= account)
            .map(|(account, server)| (Some(account), server)),
        Some(account) => match accounts.first_running(|other| other == account) {
            Some((account, server)) if read_generation.as_ref() == Some(server.generation()) => {
                Some((Some(account), server))
            }
            // It was stopped between two pages, and nothing is loaded there any more. One that
            // was started again may have threads that no page shows.
            ended => {
                incomplete |= ended.is_some();
                native_cursor = None;
                accounts
                    .first_running(|other| other > account)
                    .map(|(account, server)| (Some(account), server))
            }
        },
    };
    while let Some((account, server)) = reading {
        if account.is_none()
            && native_cursor.is_some()
            && read_generation.as_ref() != Some(server.generation())
        {
            return Err(invalid_cursor());
        }
        let retired = server.retirement();
        let read = tokio::select! {
            () = retired.cancelled() => Err(()),
            read = threads_of(params, native_cursor.take(), &server) => read,
        };
        let following = |after: Option<Uuid>| {
            accounts
                .first_running(|other| after.is_none_or(|after| other > after))
                .map(|(account, server)| (Some(account), server))
        };
        match read {
            Ok(threads) => {
                let next = match threads.next_cursor {
                    Some(next) => Some((account, Some((server.generation().clone(), next)))),
                    None => following(account).map(|(account, _)| (account, None)),
                };
                let next = next
                    .map(|(account, read)| continue_at(params, account, read))
                    .transpose()
                    .map_err(|()| unavailable())?;
                return page(
                    params,
                    ViewPage {
                        generation: Some(endpoint.generation()),
                        sessions: threads.sessions,
                        next,
                        incomplete,
                    },
                )
                .map_err(|()| unavailable());
            }
            Err(()) if account.is_none() => return Err(unavailable()),
            Err(()) => {
                // A server that ended has nothing loaded. One that runs and does not answer has.
                incomplete |= !retired.is_cancelled();
                reading = following(account);
            }
        }
    }
    page(
        params,
        ViewPage {
            generation: Some(endpoint.generation()),
            sessions: Vec::new(),
            next: None,
            incomplete,
        },
    )
    .map_err(|()| unavailable())
}

fn continue_at(
    params: &NativeSessionListParams,
    account: Option<Uuid>,
    read: Option<(CodexGeneration, String)>,
) -> Result<String, ()> {
    let (generation, native_cursor) = read.unzip();
    encode(InventoryCursor {
        generation,
        expires_at: Some(chrono::Utc::now().timestamp() + 60),
        native_cursor,
        account,
        ..InventoryCursor::start_of(params)
    })
}

struct LoadedThreads {
    sessions: Vec<Value>,
    next_cursor: Option<String>,
}

async fn threads_of(
    params: &NativeSessionListParams,
    native_cursor: Option<String>,
    admission: &NativeAdmission,
) -> Result<LoadedThreads, ()> {
    let schemas = admission.schemas().ok_or(())?;
    let schemas = schemas.as_ref();
    let mut native = NativeProtocolConnection::connect(admission.backend_path())
        .await
        .map_err(|_| ())?;
    let result = native
        .request_validated(
            schemas,
            NativeOperation::ListLoadedThreads,
            json!({"limit":params.page_size,"cursor":native_cursor}),
        )
        .await
        .map_err(|_| ())?;
    let ids = result
        .get("data")
        .and_then(Value::as_array)
        .filter(|ids| ids.len() <= params.page_size as usize)
        .ok_or(())?;
    let mut loaded_threads = Vec::new();
    for id in ids {
        let id = id.as_str().ok_or(())?;
        let read = native
            .request_validated(
                schemas,
                NativeOperation::ReadThread,
                json!({"threadId":id,"includeTurns":false}),
            )
            .await
            .map_err(|_| ())?;
        let thread = read.get("thread").ok_or(())?;
        if thread.get("id").and_then(Value::as_str) != Some(id) {
            return Err(());
        }
        if !runtime_scope_matches(&params.scope, thread) {
            continue;
        }
        let status = thread.get("status").ok_or(())?;
        if matches!(params.view, NativeSessionView::Active)
            && status.get("type").and_then(Value::as_str) != Some("active")
        {
            continue;
        }
        let name = thread.get("name").and_then(Value::as_str);
        let title = thread
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let session_id =
            collaboration_protocol::SessionId::try_from(id.to_owned()).map_err(|_| ())?;
        let source = classify_source(
            thread.get("source").and_then(Value::as_str),
            thread.get("threadSource").and_then(Value::as_str),
        );
        if !matches!(params.source, NativeSessionSource::All)
            && std::mem::discriminant(&source) != std::mem::discriminant(&params.source)
        {
            continue;
        }
        if let Some(query) = params.query.as_deref()
            && !name.is_some_and(|value| value.to_lowercase().contains(&query.to_lowercase()))
            && !title.to_lowercase().contains(&query.to_lowercase())
        {
            continue;
        }
        let session = json!({"target":{"endpoint":params.endpoint,"sessionId":session_id},"name":name,"title":title,"source":source,"gitBranch":thread.pointer("/gitInfo/branch").and_then(Value::as_str),"workingDirectory":thread.get("cwd").ok_or(())?,"observation":{"kind":"runtime","status":status,"turnId":active_turn_id(status)},"model":thread.get("model").and_then(Value::as_str),"reasoningEffort":thread.get("reasoningEffort").and_then(Value::as_str),"idleSeconds":idle_seconds_from_thread(thread)});
        loaded_threads.push((id.to_owned(), thread.clone(), session));
    }
    let mut sessions = Vec::new();
    let mut turns_query_available = true;
    for (thread_id, thread, session) in loaded_threads {
        if params.include_empty_sessions {
            sessions.push(session);
            continue;
        }
        if thread
            .get("preview")
            .and_then(Value::as_str)
            .is_some_and(|preview| !preview.is_empty())
        {
            sessions.push(session);
            continue;
        }
        if !turns_query_available {
            sessions.push(session);
            continue;
        }
        match thread_has_user_message(&mut native, schemas, &thread_id).await {
            Ok(true) => sessions.push(session),
            Ok(false) => {}
            Err(NativeConnectionError::Rejected { .. }) => {
                let rejection = native.take_last_rejection();
                if !is_unmaterialized_thread_rejection(rejection.as_ref(), &thread_id) {
                    sessions.push(session);
                }
            }
            Err(_) => {
                // A connection-level error cannot safely answer for the remaining
                // loaded rows. Preserve them instead of failing or hiding the page.
                turns_query_available = false;
                sessions.push(session);
            }
        }
    }
    let next_cursor = result.get("nextCursor").and_then(Value::as_str);
    Ok(LoadedThreads {
        next_cursor: next_cursor.map(str::to_owned),
        sessions,
    })
}

async fn thread_has_user_message(
    connection: &mut NativeProtocolConnection,
    schemas: &codex_native_integration::NativePayloadSchemas,
    thread_id: &str,
) -> Result<bool, codex_native_integration::NativeConnectionError> {
    let result = connection
        .request_validated(
            schemas,
            NativeOperation::ListTurns,
            json!({
                "threadId":thread_id,
                "limit":THREAD_TURN_PAGE_SIZE,
                "sortDirection":"asc",
                "itemsView":"summary"
            }),
        )
        .await?;
    let Ok(page) = serde_json::from_value::<ThreadTurnsPage>(result) else {
        return Ok(true);
    };
    Ok(page
        .data
        .iter()
        .flat_map(|turn| turn.items.iter())
        .any(|item| matches!(item, ThreadTurnItem::UserMessage)))
}

fn is_unmaterialized_thread_rejection(error: Option<&Value>, thread_id: &str) -> bool {
    let expected_message = format!(
        "thread {thread_id} is not materialized yet; thread/turns/list is unavailable before first user message"
    );
    error
        .and_then(|rejection| rejection.get("message"))
        .and_then(Value::as_str)
        == Some(expected_message.as_str())
        && error
            .and_then(|rejection| rejection.get("code"))
            .and_then(Value::as_i64)
            == Some(-32600)
}
