//! How a carrier client reaches the Router's collaboration operations.
//!
//! The carrier clients (Codex conversations over ACP, Codex native observation, the stdio
//! bridges) discover their carrier socket from the endpoint directory and run provider
//! operations through the Router. A CLI or bridge reaches the Router through the
//! collaboration API on the service socket; the same clients running inside the Host, as
//! tools, reach it directly.
use crate::{ClientError, CollaborationClient};
use collaboration_protocol::{
    BoundedObservationRequest, BoundedObservationResult, CodexSessionServer,
    CodexSessionServerRequest, ConversationCancelRequest, ConversationCreateRequest,
    ConversationLoadRequest, ConversationOperationSubmission, ConversationOperationWaitRequest,
    ConversationOperationWaitResult, ConversationPromptRequest, EndpointInventory, UuidIdentity,
};
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
    time::Duration,
};
use zeroize::Zeroizing;

/// An operation the Router performs for a caller inside the Host.
pub type LocalFuture<'a, TResult> =
    Pin<Box<dyn Future<Output = Result<TResult, ClientError>> + Send + 'a>>;

pub type LocalCodexCreateFuture<'a> = Pin<
    Box<
        dyn Future<
                Output = Result<
                    collaboration_protocol::ConversationCreateOutcome,
                    crate::ConversationClientError,
                >,
            > + Send
            + 'a,
    >,
>;

/// The Router's own collaboration operations, for carrier clients running inside the Host.
/// A failure is the rejection the Router published, as `ClientError::Rejected`.
pub trait LocalCollaboration: Send + Sync {
    fn service_id(&self) -> UuidIdentity;
    fn endpoints(&self) -> Result<EndpointInventory, ClientError>;
    /// Which Codex server on this Mac has the session.
    fn codex_session_server(
        &self,
        request: CodexSessionServerRequest,
    ) -> LocalFuture<'_, CodexSessionServer>;
    /// An in-process Codex create, when hosted by the managed-create lifecycle.
    fn create_codex_conversation<'a>(
        &'a self,
        _request: crate::ConversationCreateRequest,
        _access: collaboration_protocol::RouterAccess,
        _service_directory: &'a Path,
        _timeout: Duration,
    ) -> Option<LocalCodexCreateFuture<'a>> {
        None
    }
    fn create_provider_conversation(
        &self,
        request: ConversationCreateRequest,
    ) -> LocalFuture<'_, ConversationOperationSubmission>;
    fn load_provider_conversation(
        &self,
        request: ConversationLoadRequest,
    ) -> LocalFuture<'_, ConversationOperationSubmission>;
    fn prompt_provider_conversation(
        &self,
        request: ConversationPromptRequest,
    ) -> LocalFuture<'_, ConversationOperationSubmission>;
    fn cancel_provider_conversation_operation(
        &self,
        request: ConversationCancelRequest,
    ) -> LocalFuture<'_, ConversationOperationSubmission>;
    fn wait_for_provider_conversation_operation(
        &self,
        request: ConversationOperationWaitRequest,
    ) -> LocalFuture<'_, ConversationOperationWaitResult>;
    /// A bounded provider observation, handing each event to `observed` as it is collected.
    fn observe_provider_session(
        &self,
        request: BoundedObservationRequest,
        observed: Option<crate::ObservationEventSink>,
    ) -> LocalFuture<'_, BoundedObservationResult>;
}

/// Where a carrier client's collaboration operations come from.
#[derive(Clone)]
pub enum CollaborationAccess {
    /// The collaboration API on the service directory's socket: the CLIs and bridges.
    /// `bearer_token` is the caller session's Hop 1 token, presented on every API call.
    Api {
        directory: PathBuf,
        bearer_token: Option<Zeroizing<String>>,
    },
    /// The Router itself, for carrier clients running inside the Host.
    Local {
        directory: PathBuf,
        router: Arc<dyn LocalCollaboration>,
    },
}

impl CollaborationAccess {
    #[must_use]
    pub fn api(directory: &Path) -> Self {
        Self::Api {
            directory: directory.to_owned(),
            bearer_token: None,
        }
    }

    /// The collaboration API on `directory`'s socket, presenting the caller session's Hop 1
    /// bearer token as `Authorization: Bearer` on every call.
    #[must_use]
    pub fn api_with_bearer_token(directory: &Path, bearer_token: Zeroizing<String>) -> Self {
        Self::Api {
            directory: directory.to_owned(),
            bearer_token: Some(bearer_token),
        }
    }

    #[must_use]
    pub fn local(directory: &Path, router: Arc<dyn LocalCollaboration>) -> Self {
        Self::Local {
            directory: directory.to_owned(),
            router,
        }
    }

    /// The service directory carrier socket paths are relative to.
    #[must_use]
    pub fn directory(&self) -> &Path {
        match self {
            Self::Api { directory, .. } | Self::Local { directory, .. } => directory,
        }
    }

    /// Opens the endpoint directory this access reads.
    pub(crate) async fn endpoint_directory(
        &self,
        client_name: &str,
    ) -> Result<EndpointDirectoryReader, ClientError> {
        match self {
            Self::Api {
                directory,
                bearer_token,
            } => {
                let client =
                    CollaborationClient::connect(directory, client_name, env!("CARGO_PKG_VERSION"))
                        .await?;
                Ok(EndpointDirectoryReader::Api(match bearer_token {
                    Some(token) => client.with_bearer_token(token.clone()),
                    None => client,
                }))
            }
            Self::Local { router, .. } => Ok(EndpointDirectoryReader::Local(Arc::clone(router))),
        }
    }
}

/// One caller's view of the endpoint directory, which it may read more than once.
pub(crate) enum EndpointDirectoryReader {
    Api(CollaborationClient),
    Local(Arc<dyn LocalCollaboration>),
}

impl EndpointDirectoryReader {
    pub(crate) fn service_id(&self) -> UuidIdentity {
        match self {
            Self::Api(client) => client.identity().service_id.clone(),
            Self::Local(router) => router.service_id(),
        }
    }

    pub(crate) async fn codex_session_server(
        &self,
        request: CodexSessionServerRequest,
    ) -> Result<CodexSessionServer, ClientError> {
        match self {
            Self::Api(client) => client.codex_session_server(request).await,
            Self::Local(router) => router.codex_session_server(request).await,
        }
    }

    pub(crate) async fn endpoints(&self) -> Result<EndpointInventory, ClientError> {
        match self {
            Self::Api(client) => client.list_endpoints().await,
            Self::Local(router) => router.endpoints(),
        }
    }
}
