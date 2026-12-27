//! Stored catalog and live native inventory keep separate, endpoint-bound pagination.
use crate::inventory_failures::{
    INVALID_INVENTORY_PARAMETERS, NativeSessionFailure, NativeSessionFailureKind,
    NativeSessionStage,
};
use crate::response_budget::ResultByteBudget;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use collaboration_protocol::{
    CodexGeneration, NativeSessionListParams, NativeSessionListResult, NativeSessionScope,
    NativeSessionSource, NativeSessionView,
};
use collaboration_runtime::CodexBackendDirectory;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

mod loaded_view;
mod stored_view;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InventoryCursor {
    endpoint: collaboration_protocol::EndpointRef,
    view: String,
    generation: Option<CodexGeneration>,
    expires_at: Option<i64>,
    native_cursor: Option<String>,
    /// The managed account whose server the loaded and active views read. Without a native
    /// cursor they begin at its first thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account: Option<Uuid>,
    stored_time: Option<i64>,
    stored_id: Option<String>,
    #[serde(default)]
    include_empty_sessions: bool,
    scope: NativeSessionScope,
    source: NativeSessionSource,
    query: Option<String>,
}

impl InventoryCursor {
    /// The first place of the list that was asked for.
    fn start_of(params: &NativeSessionListParams) -> Self {
        Self {
            endpoint: params.endpoint.clone(),
            view: view_name(params.view).to_owned(),
            generation: None,
            expires_at: None,
            native_cursor: None,
            account: None,
            stored_time: None,
            stored_id: None,
            include_empty_sessions: params.include_empty_sessions,
            scope: params.scope.clone(),
            source: params.source,
            query: params.query.clone(),
        }
    }
}

const fn view_name(view: NativeSessionView) -> &'static str {
    match view {
        NativeSessionView::Stored => "stored",
        NativeSessionView::Loaded => "loaded",
        NativeSessionView::Active => "active",
    }
}

fn failed(kind: NativeSessionFailureKind) -> NativeSessionFailure {
    NativeSessionFailure::refused(kind, NativeSessionStage::Discovery)
}
fn classify_source(source: Option<&str>, thread_source: Option<&str>) -> NativeSessionSource {
    if matches!(
        thread_source,
        Some("subagent" | "guardian_review" | "memory_consolidation")
    ) || source == Some("subagent")
        || source.is_some_and(|value| value.contains("subagent"))
    {
        NativeSessionSource::Subagents
    } else {
        NativeSessionSource::Interactive
    }
}
/// The repository identity a `Repo` scope carries, in the shape the canonical predicate
/// takes. Every surface that resolves `--repo` goes through the one predicate.
fn repository_identity_for_scope(
    scope: &NativeSessionScope,
) -> Option<codex_native_integration::RepositoryIdentity> {
    let NativeSessionScope::Repo {
        live_roots,
        normalized_origin,
        basename,
        fallback_cwd,
    } = scope
    else {
        return None;
    };
    Some(codex_native_integration::RepositoryIdentity {
        normalized_origin: normalized_origin.clone(),
        live_roots: live_roots.clone(),
        repository_basename: basename.clone(),
        fallback_cwd: fallback_cwd.clone(),
    })
}

/// Seconds between a last-updated instant and the service clock, for every row.
fn idle_seconds_since_ms(updated_at_ms: i64) -> u64 {
    u64::try_from(
        chrono::Utc::now()
            .timestamp_millis()
            .saturating_sub(updated_at_ms)
            / 1000,
    )
    .unwrap_or(0)
}

/// Pages one Codex endpoint's stored catalog, or its loaded or active threads.
///
/// A stored page is recorded in the lifecycle journal only once it fits `budget`.
pub struct CodexSessionInventory {
    identity: collaboration_contracts::RouterIdentity,
    directory: collaboration_runtime::EndpointDirectory,
    servers: Option<Arc<dyn CodexBackendDirectory>>,
}
impl CodexSessionInventory {
    pub fn new(
        identity: collaboration_contracts::RouterIdentity,
        directory: collaboration_runtime::EndpointDirectory,
        servers: Option<Arc<dyn CodexBackendDirectory>>,
    ) -> Self {
        Self {
            identity,
            directory,
            servers,
        }
    }
    pub(crate) async fn list(
        &self,
        params: NativeSessionListParams,
        budget: ResultByteBudget,
    ) -> Result<NativeSessionListResult, NativeSessionFailure> {
        if !(1..=100).contains(&params.page_size) {
            return Err(NativeSessionFailure::InvalidRequest(
                INVALID_INVENTORY_PARAMETERS,
            ));
        }
        if params.endpoint.service_id != *self.identity.service_id() {
            return Err(failed(NativeSessionFailureKind::WrongService));
        }
        match self.directory.read_endpoint(&params.endpoint) {
            Ok(Some(_)) => {}
            Ok(None) => return Err(failed(NativeSessionFailureKind::EndpointNotFound)),
            Err(_) => return Err(failed(NativeSessionFailureKind::Unavailable)),
        }
        let Some(servers) = self
            .servers
            .as_deref()
            .filter(|servers| servers.shared().endpoint == params.endpoint)
        else {
            return Err(failed(NativeSessionFailureKind::UnsupportedCapability));
        };
        let view = view_name(params.view);
        let cursor = match &params.cursor {
            None => None,
            Some(text) => {
                if text.is_empty() || text.len() > 1024 {
                    return Err(NativeSessionFailure::InvalidRequest(
                        INVALID_INVENTORY_PARAMETERS,
                    ));
                }
                let decoded = URL_SAFE_NO_PAD
                    .decode(text)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<InventoryCursor>(&bytes).ok());
                let Some(cursor) = decoded.filter(|c| {
                    c.endpoint == params.endpoint
                        && c.view == view
                        && c.scope == params.scope
                        && c.source == params.source
                        && c.include_empty_sessions == params.include_empty_sessions
                        && c.query == params.query
                }) else {
                    return Err(NativeSessionFailure::InvalidRequest(
                        INVALID_INVENTORY_PARAMETERS,
                    ));
                };
                Some(cursor)
            }
        };
        let page = if matches!(params.view, NativeSessionView::Stored) {
            if cursor.as_ref().is_some_and(|c| {
                c.generation.is_some()
                    || c.native_cursor.is_some()
                    || c.account.is_some()
                    || c.expires_at.is_some()
                    || c.stored_id.as_ref().is_none_or(String::is_empty)
            }) {
                return Err(NativeSessionFailure::InvalidRequest(
                    INVALID_INVENTORY_PARAMETERS,
                ));
            }
            stored_view::stored_page(servers, &params, cursor, budget)
                .await
                .map_err(|()| failed(NativeSessionFailureKind::Unavailable))?
        } else {
            loaded_view::loaded_page(servers, &params, cursor).await?
        };
        if !budget.admits(&page) {
            return Err(failed(NativeSessionFailureKind::ResponseTooLarge));
        }
        Ok(page)
    }
}
fn encode(cursor: InventoryCursor) -> Result<String, ()> {
    let value = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&cursor).map_err(|_| ())?);
    if value.len() > 1024 {
        Err(())
    } else {
        Ok(value)
    }
}

struct ViewPage<'a> {
    generation: Option<&'a CodexGeneration>,
    sessions: Vec<Value>,
    next: Option<String>,
    /// Sessions of an account are missing.
    incomplete: bool,
}

fn page(
    params: &NativeSessionListParams,
    view: ViewPage<'_>,
) -> Result<NativeSessionListResult, ()> {
    let mut result = json!({"endpoint":params.endpoint,"observedAt":chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis,true),"generation":view.generation,"sessions":view.sessions});
    let fields = result.as_object_mut().ok_or(())?;
    if let Some(next) = view.next {
        fields.insert("nextCursor".into(), json!(next));
    }
    if view.incomplete {
        fields.insert("incomplete".into(), json!(true));
    }
    serde_json::from_value(result).map_err(|_| ())
}
