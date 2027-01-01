//! Routed Claude Code process launch and transcript inventory.

use super::SessionsCommandError;
use super::claude_transcript_inventory::list_stored_transcript_records;
use collaboration_client::protocol::{
    EndpointRef, NativeSessionScope, NativeSessionSource, NativeSessionView,
    ProviderSessionListParams, ProviderSessionSummary, ServiceManifest,
};
use std::{
    collections::HashSet,
    ffi::OsString,
    fs,
    io::Read as _,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

const ROUTER_PROXY_ENDPOINT_NOT_PUBLISHED: &str =
    "Router proxy endpoint not published; restart the Router Host";
const ANTHROPIC_API_PATH: &str = "/anthropic";
const ANTHROPIC_BASE_URL_ENV: &str = "ANTHROPIC_BASE_URL";
const ANTHROPIC_AUTH_TOKEN_ENV: &str = "ANTHROPIC_AUTH_TOKEN";
const PROMPT_CACHE_TTL_ENV: &str = "CLAUDE_CODE_PROMPT_CACHE_TTL";
const LOCAL_ROUTER_TOKEN_FILE: &str = "local_router_token.secret";
const CLAUDE_PROJECTS_DIRECTORY: &str = ".claude/projects";
const ROUTER_HEALTH_PATH: &str = "/healthz";
const ROUTER_PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_HTTP_STATUS_LINE_BYTES: usize = 256;
const MAX_SERVICE_MANIFEST_BYTES: u64 = 65_536;
const PROVIDER_SESSION_PAGE_SIZE: u32 = 100;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClaudeLaunchTarget {
    service_directory: PathBuf,
    secret_root: PathBuf,
    pub(super) claude_projects_directory: Option<PathBuf>,
}

#[derive(Clone)]
pub struct RoutedClaudeEnvironment {
    base_url: String,
    auth_token: String,
    prompt_cache_ttl: OsString,
}

/// Behind the Router's address Claude keeps its prompt cache for five minutes by default.
fn requested_prompt_cache_ttl(already_set: Option<OsString>) -> OsString {
    already_set.unwrap_or_else(|| OsString::from("1h"))
}

pub(crate) struct NativeClaudeInventory {
    pub(crate) sessions: Vec<ProviderSessionSummary>,
    pub(crate) read_notice: Option<String>,
    pub(crate) conflicts: Vec<collaboration_client::protocol::NativeClaudeSessionConflict>,
}

impl NativeClaudeInventory {
    fn listing_notice(&self) -> Option<String> {
        let mut notices: Vec<String> = self.read_notice.iter().cloned().collect();
        notices.extend(self.conflicts.iter().map(|conflict| {
            format!(
                "{} / {}: Session {}: {}",
                String::from(conflict.target.endpoint.service_id.clone()),
                String::from(conflict.target.endpoint.endpoint_id.clone()),
                String::from(conflict.target.session_id.clone()),
                conflict.reason.description()
            )
        }));
        (!notices.is_empty()).then(|| notices.join("; "))
    }

    fn into_records(self) -> Result<Vec<serde_json::Value>, SessionsCommandError> {
        self.sessions
            .into_iter()
            .filter_map(|session| {
                let conflict = self
                    .conflicts
                    .iter()
                    .find(|conflict| &conflict.target == session.target());
                active_claude_session_record(session).map(|mut record| {
                    if let Some(conflict) = conflict {
                        let reason = serde_json::to_value(&conflict.reason).map_err(SessionsCommandError::Json)?;
                        record.as_object_mut().ok_or_else(|| SessionsCommandError::ClaudeLaunch("Native Claude inventory is invalid. Refresh the source and try again.".to_owned()))?
                            .insert("nativeConflict".to_owned(), reason);
                    }
                    Ok(record)
                })
            })
            .collect()
    }
}

impl ClaudeLaunchTarget {
    /// Read-only route qualification. Presence is not a vendor compatibility
    /// claim; the actual launch still rechecks the source and returns its result.
    pub async fn launch_availability(
        &self,
        executable_path: Option<&str>,
    ) -> super::source_ssh_protocol::SourceNativeLaunchAvailability {
        use super::source_ssh_protocol::SourceNativeLaunchAvailability;
        use std::os::unix::fs::PermissionsExt;
        let mut executable_found = false;
        if let Some(path) = executable_path {
            for directory in std::env::split_paths(&path) {
                if let Ok(metadata) = tokio::fs::metadata(directory.join("claude")).await
                    && metadata.is_file()
                    && metadata.permissions().mode() & 0o111 != 0
                {
                    executable_found = true;
                    break;
                }
            }
        }
        if !executable_found {
            return SourceNativeLaunchAvailability::Unavailable {
                message: "Native Claude executable is unavailable on the source PATH".to_owned(),
            };
        }
        match self.routed_environment().await {
            Ok(_) => SourceNativeLaunchAvailability::Ready {
                capabilities: vec![
                    super::source_ssh_protocol::SourceNativeClaudeCapability::GuardedResume,
                ],
            },
            Err(error) => SourceNativeLaunchAvailability::Unavailable {
                message: error.to_string(),
            },
        }
    }

    pub fn resolve_for_service(
        home_directory: Option<&Path>,
        service_directory: PathBuf,
    ) -> Result<Self, SessionsCommandError> {
        if !service_directory.is_absolute() {
            return Err(SessionsCommandError::ClaudeLaunch(
                "source service directory must be absolute".to_owned(),
            ));
        }
        let router_root = service_directory
            .parent()
            .ok_or_else(|| {
                SessionsCommandError::ClaudeLaunch(
                    "Router service directory has no parent root".to_owned(),
                )
            })?
            .to_path_buf();
        let claude_projects_directory = home_directory
            .map(Path::to_path_buf)
            .filter(|home_directory| home_directory.is_absolute())
            .map(|home_directory| home_directory.join(CLAUDE_PROJECTS_DIRECTORY));

        Ok(Self {
            service_directory,
            secret_root: router_root.join("secrets"),
            claude_projects_directory,
        })
    }

    pub fn launch_arguments(
        &self,
        session_id: Option<&str>,
        passthrough_arguments: &[OsString],
    ) -> Vec<OsString> {
        // Native Claude owns its option grammar, including values that resemble
        // flags and incompatible modes. Preserve its actual result unchanged.
        let mut arguments = Vec::with_capacity(passthrough_arguments.len() + 3);
        arguments.push(OsString::from("--bg"));
        if let Some(session_id) = session_id {
            arguments.extend([OsString::from("--resume"), OsString::from(session_id)]);
        }
        arguments.extend_from_slice(passthrough_arguments);
        arguments
    }

    pub async fn routed_environment(
        &self,
    ) -> Result<RoutedClaudeEnvironment, SessionsCommandError> {
        let router_endpoint = self.router_proxy_endpoint().await?;
        preflight_router_health(router_endpoint)
            .await
            .map_err(SessionsCommandError::ClaudeLaunch)?;
        let auth_token = self.local_router_token().await?;

        Ok(RoutedClaudeEnvironment {
            base_url: format!("http://{router_endpoint}{ANTHROPIC_API_PATH}"),
            auth_token,
            prompt_cache_ttl: requested_prompt_cache_ttl(std::env::var_os(PROMPT_CACHE_TTL_ENV)),
        })
    }

    pub async fn session_records(
        &self,
        limit: usize,
    ) -> Result<(Vec<serde_json::Value>, Option<String>), SessionsCommandError> {
        let stored_records = self.stored_transcript_records().await?;
        let (active_records, active_error) = match self
            .native_session_inventory(NativeSessionView::Active, limit)
            .await
        {
            Ok(inventory) => {
                let notice = inventory.listing_notice();
                (inventory.into_records()?, notice)
            }
            Err(error) => (Vec::new(), Some(error)),
        };
        let mut records = active_records;
        records.extend(stored_records);
        records.sort_by_key(|record| std::cmp::Reverse(record_updated_at_seconds(record)));
        records.truncate(limit);
        Ok((records, active_error))
    }

    pub async fn resume_working_directory(
        &self,
        session_id: &str,
    ) -> Result<Option<PathBuf>, SessionsCommandError> {
        let Ok(inventory) = self
            .native_session_inventory(NativeSessionView::Active, usize::MAX)
            .await
        else {
            return Ok(None);
        };
        if let Some(conflict) = inventory
            .conflicts
            .iter()
            .find(|conflict| String::from(conflict.target.session_id.clone()) == session_id)
        {
            return Err(SessionsCommandError::ClaudeLaunch(format!(
                "Native Claude {} / {}, session {session_id}: {}",
                String::from(conflict.target.endpoint.service_id.clone()),
                String::from(conflict.target.endpoint.endpoint_id.clone()),
                conflict.reason.description()
            )));
        }
        Ok(recorded_working_directory(
            &inventory.into_records()?,
            session_id,
        ))
    }

    pub fn command(
        &self,
        session_id: Option<&str>,
        passthrough_arguments: &[OsString],
        working_directory: Option<&Path>,
        environment: RoutedClaudeEnvironment,
    ) -> Command {
        let mut command = Command::new("claude");
        command
            .args(self.launch_arguments(session_id, passthrough_arguments))
            .env(ANTHROPIC_BASE_URL_ENV, environment.base_url)
            .env(ANTHROPIC_AUTH_TOKEN_ENV, environment.auth_token)
            .env(PROMPT_CACHE_TTL_ENV, environment.prompt_cache_ttl);
        if let Some(working_directory) = working_directory {
            command.current_dir(working_directory);
        }
        command
    }

    pub fn attach_command(
        &self,
        job_handle: &collaboration_client::protocol::NativeClaudeJobHandle,
        working_directory: Option<&Path>,
        environment: RoutedClaudeEnvironment,
    ) -> Command {
        let mut command = Command::new("claude");
        command
            .args(["attach", &String::from(job_handle.clone())])
            .env(ANTHROPIC_BASE_URL_ENV, environment.base_url)
            .env(ANTHROPIC_AUTH_TOKEN_ENV, environment.auth_token)
            .env(PROMPT_CACHE_TTL_ENV, environment.prompt_cache_ttl);
        if let Some(directory) = working_directory {
            command.current_dir(directory);
        }
        command
    }

    pub fn foreground_command(
        &self,
        arguments: &[OsString],
        working_directory: Option<&Path>,
        environment: RoutedClaudeEnvironment,
    ) -> Command {
        let mut command = Command::new("claude");
        command
            .args(arguments)
            .env(ANTHROPIC_BASE_URL_ENV, environment.base_url)
            .env(ANTHROPIC_AUTH_TOKEN_ENV, environment.auth_token)
            .env(PROMPT_CACHE_TTL_ENV, environment.prompt_cache_ttl);
        if let Some(directory) = working_directory {
            command.current_dir(directory);
        }
        command
    }

    pub async fn service_manifest(&self) -> Result<ServiceManifest, SessionsCommandError> {
        let path = self.service_directory.join("service.json");
        tokio::task::spawn_blocking(move || read_service_manifest(&path))
            .await
            .map_err(|error| {
                SessionsCommandError::ClaudeLaunch(format!("source discovery task failed: {error}"))
            })?
            .map_err(SessionsCommandError::ClaudeLaunch)
    }

    async fn router_proxy_endpoint(&self) -> Result<SocketAddr, SessionsCommandError> {
        let manifest_path = self.service_directory.join("service.json");
        tokio::task::spawn_blocking(move || parse_router_proxy_endpoint(&manifest_path))
            .await
            .map_err(|error| {
                SessionsCommandError::ClaudeLaunch(format!(
                    "failed to read Router service discovery: {error}"
                ))
            })?
            .map_err(SessionsCommandError::ClaudeLaunch)
    }

    async fn local_router_token(&self) -> Result<String, SessionsCommandError> {
        let token_path = self.secret_root.join(LOCAL_ROUTER_TOKEN_FILE);
        let token = tokio::task::spawn_blocking(move || {
            let metadata = fs::symlink_metadata(&token_path)
                .map_err(|_| "Router is not ready: the local Router token is missing".to_owned())?;
            if !metadata.file_type().is_file() {
                return Err("Router is not ready: the local Router token is unavailable".to_owned());
            }
            let token = fs::read_to_string(&token_path).map_err(|_| {
                "Router is not ready: the local Router token is unavailable".to_owned()
            })?;
            if token.is_empty() {
                return Err("Router is not ready: the local Router token is empty".to_owned());
            }
            Ok::<_, String>(token)
        })
        .await
        .map_err(|error| {
            SessionsCommandError::ClaudeLaunch(format!(
                "Router is not ready: failed to read the local Router token: {error}"
            ))
        })?
        .map_err(SessionsCommandError::ClaudeLaunch)?;
        Ok(token)
    }

    pub(super) async fn stored_transcript_records(
        &self,
    ) -> Result<Vec<serde_json::Value>, SessionsCommandError> {
        let Some(projects_directory) = self.claude_projects_directory.clone() else {
            return Ok(Vec::new());
        };
        tokio::task::spawn_blocking(move || list_stored_transcript_records(&projects_directory))
            .await
            .map_err(|error| {
                SessionsCommandError::ClaudeLaunch(format!(
                    "failed to list stored Claude transcripts: {error}"
                ))
            })?
            .map_err(SessionsCommandError::ClaudeLaunch)
    }

    pub(crate) async fn native_session_inventory(
        &self,
        view: NativeSessionView,
        limit: usize,
    ) -> Result<NativeClaudeInventory, String> {
        let client = collaboration_client::CollaborationClient::connect(
            &self.service_directory,
            "agent-sessions-claude-list",
            env!("CARGO_PKG_VERSION"),
        )
        .await
        .map_err(|error| error.to_string())?;
        let endpoint_id = String::from("claude-local")
            .try_into()
            .map_err(|_| "Claude endpoint ID is invalid".to_owned())?;
        let endpoint = EndpointRef {
            service_id: client.identity().service_id.clone(),
            endpoint_id,
        };
        let mut sessions = Vec::new();
        let mut notice = None;
        let mut cursor = None;
        let mut seen_cursors = HashSet::new();
        let mut conflicts = Vec::new();
        while sessions.len() < limit {
            let page = client
                .list_provider_sessions(ProviderSessionListParams {
                    endpoint: endpoint.clone(),
                    view,
                    scope: NativeSessionScope::Any,
                    source: NativeSessionSource::Interactive,
                    query: None,
                    page_size: PROVIDER_SESSION_PAGE_SIZE,
                    cursor: cursor.clone(),
                })
                .await
                .map_err(|error| {
                    super::source_inventory_failure::InventoryReadFailure::from_client(&error)
                        .into_rejection()
                        .to_string()
                })?;
            if page.native_coverage.as_ref().is_some_and(|coverage| {
                coverage
                    .conflicts
                    .iter()
                    .any(|conflict| conflict.target.endpoint != endpoint)
            }) {
                return Err("invalid native conflict endpoint".to_owned());
            }
            let coverage = crate::picker_runtime_status::NativeLiveReadState::from_observation(
                if matches!(view, NativeSessionView::Stored) {
                    crate::picker_runtime_status::NativeCatalogueView::Stored
                } else {
                    crate::picker_runtime_status::NativeCatalogueView::Loaded
                },
                page.native_coverage,
            )
            .map_err(str::to_owned)?;
            if !coverage.reads_are_complete() {
                let warnings = coverage.read_warning_lines();
                notice = Some(format!(
                    "{} / {}: {}",
                    String::from(endpoint.service_id.clone()),
                    String::from(endpoint.endpoint_id.clone()),
                    warnings.join("; ")
                ));
            }
            if page.endpoint != endpoint
                || page.sessions.iter().any(|summary| {
                    !summary.is_native_claude() || summary.target().endpoint != endpoint
                })
            {
                return Err("invalid native Claude inventory".to_owned());
            }
            for session in page.sessions {
                sessions.push(session);
                if sessions.len() >= limit {
                    break;
                }
            }
            for conflict in coverage.conflicts() {
                if !conflicts.contains(conflict) {
                    conflicts.push(conflict.clone());
                }
            }
            let Some(next_cursor) = page.next_cursor else {
                break;
            };
            if !seen_cursors.insert(next_cursor.clone()) {
                return Err("Claude session inventory returned a repeated cursor".to_owned());
            }
            cursor = Some(next_cursor);
        }
        Ok(NativeClaudeInventory {
            sessions,
            read_notice: notice,
            conflicts,
        })
    }
}

fn active_claude_session_record(session: ProviderSessionSummary) -> Option<serde_json::Value> {
    match session {
        ProviderSessionSummary::ClaudeCodeInteractive {
            target,
            name,
            working_directory,
            status,
            started_at,
            updated_at,
            status_updated_at,
            kind,
            entrypoint,
            ..
        } => Some(serde_json::json!({
            "source": "active",
            "sessionId": String::from(target.session_id),
            "name": name,
            "workingDirectory": String::from(working_directory),
            "status": status,
            "startedAtUnixSeconds": started_at,
            "updatedAtUnixSeconds": updated_at,
            "statusUpdatedAtUnixSeconds": status_updated_at,
            "kind": kind,
            "entrypoint": entrypoint,
        })),
        ProviderSessionSummary::ClaudeCodeBackground {
            target,
            job_handle,
            working_directory,
            name,
            started_at,
            state,
            status,
            peer,
            ..
        } => {
            let peer_name = peer.as_ref().and_then(|peer| peer.name.clone());
            Some(serde_json::json!({
                "source":"active","sessionId":String::from(target.session_id),
                "jobHandle":String::from(job_handle),"backgroundState":state,
                "name":peer_name.or(name),"workingDirectory":String::from(working_directory),
                "liveWorkingDirectory":peer.as_ref().and_then(|peer|peer.working_directory.clone()).map(String::from),
                "status":peer.as_ref().map(|peer|peer.status).or(status),
                "startedAtUnixSeconds":peer.as_ref().map_or(started_at,|peer|peer.started_at),
                "updatedAtUnixSeconds":peer.as_ref().map(|peer|peer.updated_at),
                "statusUpdatedAtUnixSeconds":peer.as_ref().and_then(|peer|peer.status_updated_at),
                "kind":peer.as_ref().map_or("background",|peer|peer.kind.as_str()),
                "entrypoint":peer.as_ref().map(|peer|peer.entrypoint.as_str())
            }))
        }
        ProviderSessionSummary::HostedProvider { .. } => None,
    }
}

pub fn read_service_manifest(manifest_path: &Path) -> Result<ServiceManifest, String> {
    let manifest_metadata = fs::symlink_metadata(manifest_path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ROUTER_PROXY_ENDPOINT_NOT_PUBLISHED.to_owned()
        } else {
            format!("failed to read Router service discovery: {error}")
        }
    })?;
    if !manifest_metadata.is_file() || manifest_metadata.len() > MAX_SERVICE_MANIFEST_BYTES {
        return Err("Router service discovery is invalid; restart the Router Host".to_owned());
    }

    let mut manifest_bytes = Vec::new();
    fs::File::open(manifest_path)
        .and_then(|file| {
            file.take(MAX_SERVICE_MANIFEST_BYTES + 1)
                .read_to_end(&mut manifest_bytes)
        })
        .map_err(|error| format!("failed to read Router service discovery: {error}"))?;
    if manifest_bytes.len() as u64 > MAX_SERVICE_MANIFEST_BYTES {
        return Err("Router service discovery is invalid; restart the Router Host".to_owned());
    }
    let manifest: ServiceManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|_| "Router service discovery is invalid; restart the Router Host".to_owned())?;
    Ok(manifest)
}

pub fn parse_router_proxy_endpoint(manifest_path: &Path) -> Result<SocketAddr, String> {
    read_service_manifest(manifest_path)?
        .router_proxy_endpoint
        .ok_or_else(|| ROUTER_PROXY_ENDPOINT_NOT_PUBLISHED.to_owned())
}

pub async fn preflight_router_health(endpoint: SocketAddr) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + ROUTER_PREFLIGHT_TIMEOUT;
    let mut stream = tokio::time::timeout_at(deadline, TcpStream::connect(endpoint))
        .await
        .map_err(|_| "Router is not ready: connection timed out".to_owned())?
        .map_err(|error| format!("Router is not ready: {error}"))?;
    let request = format!(
        "GET {ROUTER_HEALTH_PATH} HTTP/1.1\r\nhost: {endpoint}\r\nconnection: close\r\n\r\n"
    );
    tokio::time::timeout_at(deadline, stream.write_all(request.as_bytes()))
        .await
        .map_err(|_| "Router is not ready: /healthz request timed out".to_owned())?
        .map_err(|error| format!("Router is not ready: /healthz request failed: {error}"))?;

    let mut status_line = Vec::with_capacity(64);
    while status_line.len() < MAX_HTTP_STATUS_LINE_BYTES {
        let mut byte = [0_u8; 1];
        let bytes_read = tokio::time::timeout_at(deadline, stream.read(&mut byte))
            .await
            .map_err(|_| "Router is not ready: /healthz response timed out".to_owned())?
            .map_err(|error| format!("Router is not ready: /healthz response failed: {error}"))?;
        if bytes_read == 0 {
            return Err("Router is not ready: /healthz returned no response".to_owned());
        }
        status_line.push(byte[0]);
        if byte[0] == b'\n' {
            break;
        }
    }
    if !is_successful_http_status_line(&status_line) {
        return Err("Router is not ready: /healthz did not return HTTP 200".to_owned());
    }
    Ok(())
}

fn is_successful_http_status_line(status_line: &[u8]) -> bool {
    let Ok(status_line) = std::str::from_utf8(status_line) else {
        return false;
    };
    let mut fields = status_line.split_ascii_whitespace();
    fields
        .next()
        .is_some_and(|version| version.starts_with("HTTP/"))
        && fields.next() == Some("200")
}

fn recorded_working_directory(records: &[serde_json::Value], session_id: &str) -> Option<PathBuf> {
    records
        .iter()
        .filter(|record| {
            record.get("sessionId").and_then(serde_json::Value::as_str) == Some(session_id)
                && record
                    .get("nativeConflict")
                    .is_none_or(serde_json::Value::is_null)
        })
        .find_map(|record| {
            record
                .get("liveWorkingDirectory")
                .filter(|value| !value.is_null())
                .or_else(|| record.get("workingDirectory"))
                .and_then(serde_json::Value::as_str)
                .map(PathBuf::from)
                .filter(|working_directory| working_directory.is_absolute())
        })
}

fn record_updated_at_seconds(record: &serde_json::Value) -> i64 {
    record
        .get("updatedAtUnixSeconds")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "claude_launch_target_tests.rs"]
mod tests;
