//! The rule that finds a session's server when managed accounts have servers of their own.
use crate::NativeControlBackend;
use crate::codex_backend_directory::{
    CodexBackendDirectory, CodexBackendRefusal, CodexBackendUse, CodexCatalogue, shared_catalogue,
};
use codex_native_integration::StoredThreadCatalog;
use collaboration_protocol::SessionRef;
use futures_util::future::BoxFuture;
use std::{io, path::Path, sync::Arc};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::SavedSessionPath;
use tokio::sync::Mutex;
use uuid::Uuid;

/// The servers of the managed Codex accounts, one for each account.
pub trait CodexAccountServers: Send + Sync {
    /// The account's server, if it runs. This starts nothing.
    fn running(&self, account: Uuid) -> Result<NativeControlBackend, CodexBackendRefusal>;
    /// The same server with the session loaded on it, for a client that watches it there.
    fn running_with<'a>(
        &'a self,
        account: Uuid,
        session: &'a SessionRef,
    ) -> BoxFuture<'a, Result<NativeControlBackend, CodexBackendRefusal>>;
    /// The account's server for work on this session, started when it is stopped.
    fn start_for<'a>(
        &'a self,
        account: Uuid,
        session: &'a SessionRef,
    ) -> BoxFuture<'a, Result<NativeControlBackend, CodexBackendRefusal>>;
    /// The folder of every managed account, also of one whose server is stopped.
    fn catalogues(&self) -> BoxFuture<'_, io::Result<Vec<CodexCatalogue>>>;
}

pub struct CodexAccountBackends {
    shared: NativeControlBackend,
    accounts: Arc<dyn CodexAccountServers>,
    store: Arc<Mutex<ProviderOperationStore>>,
}

impl CodexAccountBackends {
    #[must_use]
    pub fn new(
        shared: NativeControlBackend,
        accounts: Arc<dyn CodexAccountServers>,
        store: Arc<Mutex<ProviderOperationStore>>,
    ) -> Self {
        Self {
            shared,
            accounts,
            store,
        }
    }

    /// The account a session belongs to. `None` is the shared server.
    async fn account_of(&self, session: &SessionRef) -> Result<Option<Uuid>, CodexBackendRefusal> {
        // A row that cannot be read may be a managed session. Taking it for the owner's
        // would send it to the wrong server.
        let saved = self.store.lock().await.saved_session_path(session).await;
        match saved.map_err(|_| CodexBackendRefusal::Unavailable)? {
            Some(SavedSessionPath::Account(account)) => Ok(Some(account.as_uuid())),
            Some(SavedSessionPath::BeforeAccounts) => Ok(None),
            None => self.account_holding_thread(session).await,
        }
    }

    /// A thread that the Router never stored: the owner's own, one that a person forked or
    /// began inside a managed session, or one whose create died before its row was saved.
    /// The account folders are the Router's alone, so a thread in one belongs to it.
    async fn account_holding_thread(
        &self,
        session: &SessionRef,
    ) -> Result<Option<Uuid>, CodexBackendRefusal> {
        let thread = String::from(session.session_id.clone());
        // The owner's own sessions end here, whatever state an account folder is in. A
        // shared catalogue that cannot be read settles nothing, and the search goes on.
        if holds_thread(&self.shared.codex_home, &thread).await == Ok(true) {
            return Ok(None);
        }
        let accounts = self.accounts.catalogues().await;
        let mut unread = false;
        for catalogue in accounts.map_err(|_| CodexBackendRefusal::Unavailable)? {
            match holds_thread(&catalogue.codex_home, &thread).await {
                Ok(true) => return Ok(catalogue.account),
                Ok(false) => {}
                Err(Unread) => unread = true,
            }
        }
        if unread {
            Err(CodexBackendRefusal::Unavailable)
        } else {
            Ok(None)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Unread;

async fn holds_thread(codex_home: &Path, thread: &str) -> Result<bool, Unread> {
    // A folder in which Codex never ran has no catalogue.
    match tokio::fs::try_exists(codex_home.join("state_5.sqlite")).await {
        Ok(false) => return Ok(false),
        Ok(true) => {}
        Err(_) => return Err(Unread),
    }
    let catalogue = StoredThreadCatalog::open_with_short_wait(codex_home)
        .await
        .map_err(|_| Unread)?;
    let found = catalogue.contains_thread(thread).await;
    catalogue.close().await;
    found.map_err(|_| Unread)
}

impl CodexBackendDirectory for CodexAccountBackends {
    fn shared(&self) -> &NativeControlBackend {
        &self.shared
    }
    fn for_session<'a>(
        &'a self,
        session: &'a SessionRef,
        purpose: CodexBackendUse,
    ) -> BoxFuture<'a, Result<NativeControlBackend, CodexBackendRefusal>> {
        Box::pin(async move {
            let Some(account) = self.account_of(session).await? else {
                return Ok(self.shared.clone());
            };
            match purpose {
                CodexBackendUse::Observe => self.accounts.running(account),
                CodexBackendUse::Attach => self.accounts.running_with(account, session).await,
                CodexBackendUse::Dispatch => self.accounts.start_for(account, session).await,
            }
        })
    }
    fn running_account(&self, account: Uuid) -> Result<NativeControlBackend, CodexBackendRefusal> {
        self.accounts.running(account)
    }
    fn catalogues(&self) -> BoxFuture<'_, io::Result<Vec<CodexCatalogue>>> {
        Box::pin(async move {
            let mut all = vec![shared_catalogue(&self.shared)];
            all.extend(self.accounts.catalogues().await?);
            Ok(all)
        })
    }
}
