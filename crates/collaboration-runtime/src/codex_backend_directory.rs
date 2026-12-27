//! Which Codex server serves a session: the one the owner's own Codex uses, or the one of
//! the account the session belongs to.
use crate::NativeControlBackend;
use collaboration_protocol::SessionRef;
use futures_util::future::BoxFuture;
use std::{io, path::PathBuf, sync::Arc};
use uuid::Uuid;

/// What a caller needs the server for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodexBackendUse {
    /// Look at the session. This never starts a server.
    Observe,
    /// Watch the session through a connection of one's own, which loads it on its server.
    /// This never starts a server either.
    Attach,
    /// Work on the session. A stopped server is started first, however long that takes.
    Dispatch,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CodexBackendRefusal {
    /// Only for `Observe`. The session can be woken.
    #[error("the Codex server of this session's account is not running")]
    NotRunning,
    /// The same, and somebody's work on the account is starting it now.
    #[error("the Codex server of this session's account is starting")]
    Starting,
    /// The account may not serve, or its server did not start. The text says why.
    #[error("{0}")]
    Account(String),
    /// Where the session belongs could not be read. Trying again can help.
    #[error("the Codex server of this session could not be determined")]
    Unavailable,
}

/// A Codex folder with a stored thread catalogue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodexCatalogue {
    pub codex_home: PathBuf,
    /// The managed account it belongs to. `None` for the owner's own folder.
    pub account: Option<Uuid>,
}

pub trait CodexBackendDirectory: Send + Sync {
    /// The server the owner's own Codex uses.
    fn shared(&self) -> &NativeControlBackend;
    fn for_session<'a>(
        &'a self,
        session: &'a SessionRef,
        purpose: CodexBackendUse,
    ) -> BoxFuture<'a, Result<NativeControlBackend, CodexBackendRefusal>>;
    /// Every Codex folder, the shared one first.
    fn catalogues(&self) -> BoxFuture<'_, io::Result<Vec<CodexCatalogue>>>;
}

/// Every session is on the shared server. This reads no account.
pub struct SharedCodexBackend(NativeControlBackend);

impl From<NativeControlBackend> for Arc<dyn CodexBackendDirectory> {
    fn from(backend: NativeControlBackend) -> Self {
        Arc::new(SharedCodexBackend(backend))
    }
}

impl CodexBackendDirectory for SharedCodexBackend {
    fn shared(&self) -> &NativeControlBackend {
        &self.0
    }
    fn for_session<'a>(
        &'a self,
        _: &'a SessionRef,
        _: CodexBackendUse,
    ) -> BoxFuture<'a, Result<NativeControlBackend, CodexBackendRefusal>> {
        Box::pin(std::future::ready(Ok(self.0.clone())))
    }
    fn catalogues(&self) -> BoxFuture<'_, io::Result<Vec<CodexCatalogue>>> {
        Box::pin(std::future::ready(Ok(vec![shared_catalogue(&self.0)])))
    }
}

pub(crate) fn shared_catalogue(shared: &NativeControlBackend) -> CodexCatalogue {
    CodexCatalogue {
        codex_home: shared.codex_home.clone(),
        account: None,
    }
}
