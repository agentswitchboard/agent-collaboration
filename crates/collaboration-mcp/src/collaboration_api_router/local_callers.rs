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
    collections::HashSet,
    future::Future,
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use switchboard_harness_baseline::{RouterDescent, RouterTools};
use tokio::{
    net::TcpListener,
    sync::{OnceCell, OwnedSemaphorePermit, Semaphore},
};
use tokio_util::sync::CancellationToken;

/// How long a request waits to learn who asks, for a place and the look together. The look takes
/// some milliseconds.
const LONGEST_LOOK: Duration = Duration::from_millis(200);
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

/// How the listener for this Mac tells its callers apart.
#[derive(Clone)]
pub struct LocalCallers {
    descent: Arc<dyn CallerDescent>,
    clock: Arc<dyn RuntimeClock>,
    places: Arc<Semaphore>,
    said: Arc<Mutex<HashSet<String>>>,
}

impl LocalCallers {
    #[must_use]
    pub fn new(descent: Arc<dyn CallerDescent>, clock: Arc<dyn RuntimeClock>) -> Self {
        Self {
            descent,
            clock,
            places: Arc::new(Semaphore::new(MOST_LOOKS)),
            said: Arc::default(),
        }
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
struct LocalListener {
    callers: LocalCallers,
    shutdown: CancellationToken,
}

/// One accepted connection. All its requests come from the same program, so it is looked up
/// once, when the first request without a credential arrives.
#[derive(Clone)]
struct LocalConnection {
    caller: SocketAddr,
    listener: Option<SocketAddr>,
    descent: Arc<OnceCell<RouterDescent>>,
}

impl Connected<IncomingStream<'_, TcpListener>> for LocalConnection {
    fn connect_info(stream: IncomingStream<'_, TcpListener>) -> Self {
        Self {
            caller: *stream.remote_addr(),
            listener: stream.io().local_addr().ok(),
            descent: Arc::default(),
        }
    }
}

impl LocalConnection {
    async fn descent(&self, local: &LocalListener) -> &RouterDescent {
        self.descent
            .get_or_init(|| async {
                let descent = self.look(local).await;
                if let RouterDescent::Unknown { why } = &descent {
                    local.callers.say_unknown(why);
                }
                descent
            })
            .await
    }

    async fn look(&self, local: &LocalListener) -> RouterDescent {
        let unknown = |why: &str| RouterDescent::Unknown {
            why: why.to_owned(),
        };
        let Some(listener) = self.listener else {
            return unknown("the connection has ended");
        };
        let callers = &local.callers;
        let mut why_late = "too many programs are looked at already";
        let look = async {
            let place = callers.place().await?;
            why_late = "the look took too long";
            let look = callers.descent.of_connection(self.caller, listener, place);
            Some(look.await)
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

/// Runs behind the check of the request's credential.
pub(super) async fn offer_tools_once(request: Request, next: Next) -> Response {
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
    match connection.descent(&local).await {
        RouterDescent::BelowARouter => {
            (StatusCode::NOT_FOUND, session_has_its_tools()).into_response()
        }
        RouterDescent::NotBelowARouter | RouterDescent::Unknown { .. } => next.run(request).await,
    }
}

fn session_has_its_tools() -> String {
    let [session, coordination, workspace] = RouterTools::ALL.map(RouterTools::session_server);
    format!("This session has the Router's tools as {session}, {coordination} and {workspace}.")
}

#[cfg(test)]
#[path = "local_callers_test.rs"]
mod tests;
