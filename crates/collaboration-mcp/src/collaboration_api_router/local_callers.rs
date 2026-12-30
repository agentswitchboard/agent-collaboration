//! The listener for this Mac offers its tools once.
//!
//! A session that a Router started has the Router's tools from the session set, whose requests
//! carry the session's token. Some programs load the servers of the person's own settings as
//! well, and those can name this listener too. A request without a credential from such a
//! session is answered as if nothing were served here, so the program offers nothing for it.
//!
//! This is a convenience and protects nothing. In any doubt a request is served.

use super::{CollaborationApiRouter, stop_with_its_calls};
use crate::session_read_admission::VerifiedHttpCaller;
use axum::{
    Extension,
    extract::{ConnectInfo, Request, connect_info::Connected},
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
    serve::IncomingStream,
};
use collaboration_contracts::McpAuthenticatedCaller;
use router_clock::RuntimeClock;
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use switchboard_harness_baseline::{
    ClaudeRunSessionClaim, ObservedProcessSignature, ObservedRunKey, RouterDescent, RouterTools,
    RunningProgram, router_descent,
};
use tokio::{
    net::TcpListener,
    sync::{OnceCell, OwnedSemaphorePermit, Semaphore},
};
use tokio_util::sync::CancellationToken;

/// How long a request waits to learn who asks, for a place and the look together. The look takes
/// some milliseconds.
pub(crate) const LONGEST_LOOK: Duration = Duration::from_millis(200);
/// How many looks run at once. Each goes through all programs of the user on a thread that the
/// Router's stores need too. One Antigravity opens three connections at the same moment.
const MOST_LOOKS: usize = 4;
/// How many reasons are remembered as said. A Router runs for months.
const MOST_REASONS: usize = 1024;

const SERVED_IN_DOUBT: &str = "it is not known whether a Router started the program that asks for \
                               the Router's tools; it gets them";

/// One of the few places for looks that run at the same time. A look can go on after nobody waits
/// for its answer any more, so the look itself keeps the place until it has ended.
#[derive(Debug)]
pub struct LookPlace {
    _permit: OwnedSemaphorePermit,
}

/// Tells whether the program at the other end of a connection is a session that a Router
/// started.
pub trait CallerDescent: Send + Sync {
    /// Drops `place` when the look has ended, and not before.
    fn of_connection(
        &self,
        caller: SocketAddr,
        listener: SocketAddr,
        place: LookPlace,
    ) -> Pin<Box<dyn Future<Output = RouterDescent> + Send + '_>>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObservedAncestor {
    pub process: i32,
    pub name: String,
    pub file: Option<std::path::PathBuf>,
    pub is_of_this_user: bool,
}
impl ObservedAncestor {
    pub(crate) fn running(&self) -> RunningProgram<'_> {
        RunningProgram {
            process: self.process,
            name: &self.name,
            file: self.file.as_deref(),
            is_of_this_user: self.is_of_this_user,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObservedConnection {
    pub descent: RouterDescent,
    pub run: Option<ObservedRunKey>,
    pub ancestry: Vec<ObservedAncestor>,
    pub reaches_the_top: bool,
    pub lookup_error: Option<String>,
}
impl ObservedConnection {
    pub fn from_ancestry(
        run: ObservedRunKey,
        ancestry: Vec<ObservedAncestor>,
        reaches_the_top: bool,
    ) -> Self {
        let programs: Vec<_> = ancestry.iter().map(ObservedAncestor::running).collect();
        let descent = router_descent(&programs, reaches_the_top);
        Self {
            descent,
            run: Some(run),
            ancestry,
            reaches_the_top,
            lookup_error: None,
        }
    }
    pub fn unknown(why: String) -> Self {
        Self::descent_only(RouterDescent::Unknown { why })
    }
    fn descent_only(descent: RouterDescent) -> Self {
        let lookup_error = match &descent {
            RouterDescent::Unknown { why } => Some(why.clone()),
            RouterDescent::BelowARouter | RouterDescent::NotBelowARouter => None,
        };
        Self {
            descent,
            run: None,
            ancestry: Vec::new(),
            reaches_the_top: false,
            lookup_error,
        }
    }
}

/// Only the first operation participates in deciding whether to offer tools.
pub trait LocalPeerObserver: Send + Sync {
    fn inspect_connection(
        &self,
        caller: SocketAddr,
        listener: SocketAddr,
        place: LookPlace,
    ) -> Pin<Box<dyn Future<Output = ObservedConnection> + Send + '_>>;
    fn process_signature(
        &self,
        run: ObservedRunKey,
    ) -> Pin<Box<dyn Future<Output = Result<ObservedProcessSignature, String>> + Send + '_>>;
    fn lookup_claude_session(
        &self,
        run: ObservedRunKey,
    ) -> Pin<Box<dyn Future<Output = ClaudeRunSessionClaim> + Send + '_>>;
    fn is_run_alive(&self, run: ObservedRunKey) -> Pin<Box<dyn Future<Output = bool> + Send + '_>>;
}

enum PeerLookup {
    Descent(Arc<dyn CallerDescent>),
    Observe(Arc<dyn LocalPeerObserver>),
}

type ChatRuns = HashMap<(&'static str, String), Vec<ObservedRunKey>>;

#[derive(Default)]
struct ObservationCache {
    signatures: Mutex<HashMap<ObservedRunKey, Arc<OnceCell<ObservedProcessSignature>>>>,
    logged: Mutex<HashSet<(ObservedRunKey, Option<String>)>>,
    seen_by_chat: Mutex<ChatRuns>,
}

/// How the listener for this Mac tells its callers apart.
#[derive(Clone)]
pub struct LocalCallers {
    lookup: Arc<PeerLookup>,
    cache: Arc<ObservationCache>,
    pub(crate) clock: Arc<dyn RuntimeClock>,
    places: Arc<Semaphore>,
    said: Arc<Mutex<HashSet<String>>>,
}

impl LocalCallers {
    #[must_use]
    pub fn new(descent: Arc<dyn CallerDescent>, clock: Arc<dyn RuntimeClock>) -> Self {
        Self::with_lookup(PeerLookup::Descent(descent), clock)
    }
    pub fn with_peer_observer(
        observer: Arc<dyn LocalPeerObserver>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self::with_lookup(PeerLookup::Observe(observer), clock)
    }
    fn with_lookup(lookup: PeerLookup, clock: Arc<dyn RuntimeClock>) -> Self {
        Self {
            lookup: Arc::new(lookup),
            cache: Arc::default(),
            clock,
            places: Arc::new(Semaphore::new(MOST_LOOKS)),
            said: Arc::default(),
        }
    }

    pub(crate) fn observer(&self) -> Option<&dyn LocalPeerObserver> {
        match self.lookup.as_ref() {
            PeerLookup::Observe(observer) => Some(observer.as_ref()),
            PeerLookup::Descent(_) => None,
        }
    }

    pub(crate) async fn signature(
        &self,
        observer: &dyn LocalPeerObserver,
        run: ObservedRunKey,
    ) -> Result<(ObservedProcessSignature, bool), String> {
        // Concurrent connections of one program share the lookup. Errors leave its cell empty.
        let cell = {
            let mut cache = self
                .cache
                .signatures
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if cache.len() >= 512 && !cache.contains_key(&run) {
                cache.clear();
            }
            cache.entry(run).or_default().clone()
        };
        let mut hit = true;
        let sig = cell
            .get_or_try_init(|| async {
                hit = false;
                let mut signature = observer.process_signature(run).await?;
                signature.entitlement_keys.sort_unstable();
                signature.entitlement_keys.dedup();
                Ok::<_, String>(signature)
            })
            .await?;
        if hit {
            return Ok((sig.clone(), true));
        }
        let mut logged = self
            .cache
            .logged
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let key = (run, sig.cdhash_hex.clone());
        if logged.len() >= 1024 && !logged.contains(&key) {
            logged.clear()
        }
        let first = logged.insert(key);
        drop(logged);
        if first {
            tracing::info!(
                target: "local_caller_signature",
                caller_pid = run.process,
                caller_started_secs = run.started_seconds,
                caller_started_microseconds = run.started_microseconds,
                signature_category = ?sig.category,
                signature_team_id = sig.team_id.as_deref(),
                signature_identifier = sig.identifier.as_deref(),
                signature_cdhash = sig.cdhash_hex.as_deref(),
                signature_status_flags = sig.status_flags,
                entitlement_keys = ?sig.entitlement_keys,
                has_non_empty_der_entitlements = sig.has_non_empty_der_entitlements,
            );
        }
        Ok((sig.clone(), false))
    }

    /// A shared server can call on behalf of several chats. Its continued existence
    /// says nothing about which of those chats it still has open.
    pub(crate) async fn other_live_runs_seen(
        &self,
        observer: &dyn LocalPeerObserver,
        run: ObservedRunKey,
        program: &'static str,
        chat: &str,
    ) -> Vec<i32> {
        let key = (program, chat.to_owned());
        let history = || {
            self.cache
                .seen_by_chat
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        // Record the call before probing, so concurrent callers cannot both see an empty set.
        let previous = {
            let mut map = history();
            if map.len() >= 1024 && !map.contains_key(&key) {
                map.clear()
            }
            let runs = map.entry(key.clone()).or_default();
            if !runs.contains(&run) {
                if runs.len() >= 1024 {
                    runs.clear()
                }
                runs.push(run);
            }
            runs.clone()
        };
        let mut live_pids = Vec::new();
        for other in previous.into_iter().filter(|other| *other != run) {
            if observer.is_run_alive(other).await {
                live_pids.push(other.process)
            } else if let Some(runs) = history().get_mut(&key) {
                runs.retain(|old| *old != other)
            }
        }
        live_pids.sort_unstable();
        live_pids.dedup();
        live_pids
    }

    async fn place(&self) -> Option<LookPlace> {
        let permit = Arc::clone(&self.places).acquire_owned().await.ok()?;
        Some(LookPlace { _permit: permit })
    }

    /// Says once for each reason that a caller is unknown. A reason names the run of the program,
    /// and a person's Codex chats open connections all day.
    fn say_unknown(&self, why: &str) {
        let is_new = {
            let mut said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
            if said.len() >= MOST_REASONS {
                said.clear();
            }
            said.insert(why.to_owned())
        };
        if is_new {
            tracing::info!(why, "{SERVED_IN_DOUBT}");
        } else {
            tracing::debug!(why, "{SERVED_IN_DOUBT}");
        }
    }
}

/// What every connection of the listener shares.
#[derive(Clone)]
pub(crate) struct LocalListener {
    pub(crate) callers: LocalCallers,
    pub(crate) shutdown: CancellationToken,
}

/// One accepted connection. All its requests come from the same program, so it is looked up
/// once, when the first request without a credential arrives.
#[derive(Clone)]
pub(crate) struct LocalConnection {
    caller: SocketAddr,
    listener: Option<SocketAddr>,
    observation: Arc<OnceCell<ObservedConnection>>,
}

impl Connected<IncomingStream<'_, TcpListener>> for LocalConnection {
    fn connect_info(stream: IncomingStream<'_, TcpListener>) -> Self {
        Self {
            caller: *stream.remote_addr(),
            listener: stream.io().local_addr().ok(),
            observation: Arc::default(),
        }
    }
}

impl LocalConnection {
    pub(crate) async fn observed(&self, local: &LocalListener) -> &ObservedConnection {
        self.observation
            .get_or_init(|| async {
                let observed = self.look(local).await;
                if let RouterDescent::Unknown { why } = &observed.descent {
                    local.callers.say_unknown(why);
                }
                observed
            })
            .await
    }

    async fn look(&self, local: &LocalListener) -> ObservedConnection {
        let unknown = |why: &str| ObservedConnection::unknown(why.to_owned());
        let Some(listener) = self.listener else {
            return unknown("the connection has ended");
        };
        let callers = &local.callers;
        let mut why_late = "too many programs are looked at already";
        let look = async {
            let place = callers.place().await?;
            why_late = "the look took too long";
            Some(match callers.lookup.as_ref() {
                PeerLookup::Descent(descent) => ObservedConnection::descent_only(
                    descent.of_connection(self.caller, listener, place).await,
                ),
                PeerLookup::Observe(observer) => {
                    observer
                        .inspect_connection(self.caller, listener, place)
                        .await
                }
            })
        };
        let looked = tokio::select! {
            looked = router_clock::timeout(callers.clock.as_ref(), LONGEST_LOOK, look) => looked,
            () = local.shutdown.cancelled() => return unknown("the Router stops"),
        };
        looked.ok().flatten().unwrap_or_else(|| unknown(why_late))
    }
}

/// Serves the copy for this Mac's own programs as [`super::serve_collaboration_api`] does, and
/// tells its callers apart by `callers`.
pub async fn serve_local_collaboration_api(
    listener: TcpListener,
    api: CollaborationApiRouter,
    callers: LocalCallers,
    shutdown: CancellationToken,
) -> io::Result<()> {
    let CollaborationApiRouter {
        router,
        tool_calls,
        call_grace,
    } = api;
    let service = router
        .layer(Extension(LocalListener {
            callers,
            shutdown: shutdown.clone(),
        }))
        .into_make_service_with_connect_info::<LocalConnection>();
    let serving = axum::serve(listener, service)
        .with_graceful_shutdown(shutdown.clone().cancelled_owned())
        .into_future();
    stop_with_its_calls(serving, tool_calls, call_grace, shutdown).await
}

#[derive(Clone, Copy)]
pub(crate) struct LookStarted(pub(crate) router_clock::ClockInstant);

/// Runs behind the check of the request's credential.
pub(super) async fn offer_tools_once(mut request: Request, next: Next) -> Response {
    let has_credential = !matches!(
        request.extensions().get::<VerifiedHttpCaller>(),
        Some(VerifiedHttpCaller::Agent(McpAuthenticatedCaller::Unproven))
    );
    if has_credential {
        return next.run(request).await;
    }
    let connection = request.extensions().get::<ConnectInfo<LocalConnection>>();
    let local = request.extensions().get::<LocalListener>();
    let (Some(ConnectInfo(connection)), Some(local)) = (connection.cloned(), local.cloned()) else {
        return next.run(request).await;
    };
    let started = LookStarted(local.callers.clock.monotonic_now());
    match &connection.observed(&local).await.descent {
        RouterDescent::BelowARouter => {
            (StatusCode::NOT_FOUND, session_has_its_tools()).into_response()
        }
        RouterDescent::NotBelowARouter | RouterDescent::Unknown { .. } => {
            request.extensions_mut().insert(started);
            next.run(request).await
        }
    }
}

fn session_has_its_tools() -> String {
    let [session, coordination, workspace] = RouterTools::ALL.map(RouterTools::session_server);
    format!("This session has the Router's tools as {session}, {coordination} and {workspace}.")
}

#[cfg(test)]
#[path = "local_callers_test.rs"]
mod tests;
