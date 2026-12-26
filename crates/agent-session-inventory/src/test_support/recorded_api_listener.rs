//! Test-only wire observer forwards every call to the genuine API unchanged.
//! It records actual method arguments and never manufactures a tool response or provider rejection.
use axum::{Router, body::Body, extract::State, response::Response, routing::post};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

struct RecorderState {
    /// Each served path and the genuine API URL its calls are forwarded to.
    routes: Vec<(String, String)>,
    client: reqwest::Client,
    requests: Mutex<Vec<serde_json::Value>>,
    shutdown: CancellationToken,
}

pub struct RecordedApiListener {
    pub url: Option<String>,
    state: Arc<RecorderState>,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
}

impl RecordedApiListener {
    pub async fn start(api_url: String, shutdown: CancellationToken) -> std::io::Result<Self> {
        super::install_tls_provider().map_err(std::io::Error::other)?;
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        let state = Arc::new(RecorderState {
            routes: vec![("/mcp/session".to_owned(), api_url)],
            client: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(std::io::Error::other)?,
            requests: Mutex::new(Vec::new()),
            shutdown: shutdown.clone(),
        });
        let router = Router::new()
            .route("/mcp/session", post(record_call))
            .with_state(Arc::clone(&state));
        let task = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(shutdown.cancelled_owned())
                .await
        });
        Ok(Self {
            url: Some(format!("http://{address}/mcp/session")),
            state,
            task,
        })
    }

    #[expect(
        clippy::unused_async,
        reason = "The async listener fixture defers socket creation until its caller awaits setup."
    )]
    pub async fn start_on_unix(
        api: &collaboration_client::protocol::McpEndpointSelectors,
        path: &std::path::Path,
        shutdown: CancellationToken,
    ) -> std::io::Result<Self> {
        super::install_tls_provider().map_err(std::io::Error::other)?;
        let listener = tokio::net::UnixListener::bind(path)?;
        let routes: Vec<(String, String)> =
            collaboration_client::protocol::McpEndpoint::WITH_ROUTER_TOOLS
                .into_iter()
                .filter_map(|endpoint| {
                    Some((
                        endpoint.path().to_owned(),
                        api.selector(endpoint)?.url.clone(),
                    ))
                })
                .collect();
        let mut router = Router::new();
        for (served, _) in &routes {
            router = router.route(served, post(record_call));
        }
        let state = Arc::new(RecorderState {
            routes,
            client: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(std::io::Error::other)?,
            requests: Mutex::new(Vec::new()),
            shutdown: shutdown.clone(),
        });
        let router = router.with_state(Arc::clone(&state));
        let task = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(shutdown.cancelled_owned())
                .await
        });
        Ok(Self {
            url: None,
            state,
            task,
        })
    }

    pub fn arguments_for(&self, method: &str) -> Vec<serde_json::Value> {
        self.state
            .requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|request| {
                request
                    .pointer("/params/name")
                    .and_then(serde_json::Value::as_str)
                    == Some(method)
            })
            .filter_map(|request| request.pointer("/params/arguments").cloned())
            .collect()
    }

    pub fn call_count(&self, method: &str) -> usize {
        self.state
            .requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|observed| {
                observed
                    .pointer("/params/name")
                    .and_then(serde_json::Value::as_str)
                    == Some(method)
            })
            .count()
    }

    pub async fn finish(self) -> std::io::Result<()> {
        tokio::time::timeout(Duration::from_secs(2), self.task)
            .await
            .map_err(std::io::Error::other)?
            .map_err(std::io::Error::other)?
    }
}

async fn record_call(
    State(state): State<Arc<RecorderState>>,
    request: axum::extract::Request,
) -> Result<Response, axum::http::StatusCode> {
    let (parts, body) = request.into_parts();
    let bytes = axum::body::to_bytes(
        body,
        collaboration_client::protocol::MAX_CONTROL_FRAME_BYTES,
    )
    .await
    .map_err(|_| axum::http::StatusCode::PAYLOAD_TOO_LARGE)?;
    let message: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| axum::http::StatusCode::BAD_REQUEST)?;
    if message
        .pointer("/params/name")
        .and_then(serde_json::Value::as_str)
        .is_some()
    {
        state
            .requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(message);
    }
    let api_url = state
        .routes
        .iter()
        .find(|(served, _)| served == parts.uri.path())
        .map(|(_, url)| url.as_str())
        .ok_or(axum::http::StatusCode::NOT_FOUND)?;
    let mut forwarded = state.client.post(api_url);
    for header in [
        reqwest::header::CONTENT_TYPE,
        reqwest::header::ACCEPT,
        reqwest::header::HeaderName::from_static("mcp-protocol-version"),
    ] {
        if let Some(value) = parts.headers.get(&header) {
            forwarded = forwarded.header(header, value);
        }
    }
    let response = tokio::select! {
        _ = state.shutdown.cancelled() => return Err(axum::http::StatusCode::BAD_GATEWAY),
        response = forwarded.body(bytes).send() => {
            response.map_err(|_| axum::http::StatusCode::BAD_GATEWAY)?
        }
    };
    let status = response.status();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .cloned();
    let body = tokio::select! {
        _ = state.shutdown.cancelled() => return Err(axum::http::StatusCode::BAD_GATEWAY),
        body = response.bytes() => body.map_err(|_| axum::http::StatusCode::BAD_GATEWAY)?,
    };
    let mut response = Response::builder().status(status);
    if let Some(content_type) = content_type {
        response = response.header(reqwest::header::CONTENT_TYPE, content_type);
    }
    response
        .body(Body::from(body))
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)
}
