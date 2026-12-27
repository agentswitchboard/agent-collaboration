//! Which Codex servers this runtime has: the owner's shared one, and with accounts on, one
//! for each managed account beside it.
use super::{account_startup::StartupAccounts, managed_codex_composition::CodexCreateAccounts};
use crate::{
    codex_managed_workers::{ManagedCodexInputs, ManagedCodexServers},
    codex_server_schemas::CodexServerSchemas,
};
use codex_native_integration::NativeSchemaExport;
use collaboration_protocol::SessionRef;
use collaboration_runtime::{
    CodexAccountBackends, CodexAccountServers, CodexBackendDirectory, CodexBackendRefusal,
    CodexCatalogue, CodexGenerationSequence, NativeControlBackend,
};
use futures_util::future::BoxFuture;
use router_clock::RuntimeClock;
use std::{
    io,
    path::Path,
    sync::{Arc, Weak},
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;

/// Each account's exports of Codex's message schemas.
const MANAGED_SCHEMAS: &str = "native-schema-managed";

pub(super) struct CodexServersInputs<'a> {
    pub shared: NativeControlBackend,
    /// None with accounts off.
    pub accounts: Option<&'a StartupAccounts>,
    pub store: Option<&'a Arc<Mutex<ProviderOperationStore>>>,
    pub generations: CodexGenerationSequence,
    pub schema: Option<Arc<NativeSchemaExport>>,
    pub directory: &'a Path,
    pub clock: Arc<dyn RuntimeClock>,
}

pub(super) fn compose(
    inputs: CodexServersInputs<'_>,
) -> io::Result<(Arc<dyn CodexBackendDirectory>, CodexCreateAccounts)> {
    let Some(accounts) = inputs.accounts else {
        return Ok((inputs.shared.into(), CodexCreateAccounts::Off));
    };
    let store = inputs
        .store
        .cloned()
        .ok_or_else(|| io::Error::other("Codex accounts need the session store"))?;
    let (servers, creates): (Arc<dyn CodexAccountServers>, _) = match accounts.owner.clone() {
        None => (Arc::new(NobodysAccounts), CodexCreateAccounts::WithoutOwner),
        Some(owner) => {
            let servers = ManagedCodexServers::new(ManagedCodexInputs {
                accounts: accounts.runtime.clone(),
                owner,
                endpoint: inputs.shared.endpoint.clone(),
                generations: inputs.generations,
                schemas: CodexServerSchemas::new(
                    inputs.directory.join(MANAGED_SCHEMAS),
                    inputs.schema,
                ),
                executable: accounts.runtime.codex_login_executable.clone(),
                clock: inputs.clock,
            });
            let of_runtime = Arc::new(AccountsOfRuntime(Arc::downgrade(&servers)));
            (of_runtime, CodexCreateAccounts::On(servers))
        }
    };
    let directory = CodexAccountBackends::new(inputs.shared, servers, store);
    Ok((Arc::new(directory), creates))
}

/// The servers as everyone but their runtime holds them. The accounts' own notices go out
/// through a route that asks this directory, so a strong hold here would keep the accounts
/// and their stores alive forever (T-0083).
struct AccountsOfRuntime(Weak<ManagedCodexServers>);

impl AccountsOfRuntime {
    fn servers(&self) -> Result<Arc<ManagedCodexServers>, CodexBackendRefusal> {
        let stopped = || CodexBackendRefusal::Account("the Router is stopping".to_owned());
        self.0.upgrade().ok_or_else(stopped)
    }
}

impl CodexAccountServers for AccountsOfRuntime {
    fn running(&self, account: uuid::Uuid) -> Result<NativeControlBackend, CodexBackendRefusal> {
        self.servers()?.running(account)
    }
    fn running_with<'a>(
        &'a self,
        account: uuid::Uuid,
        session: &'a SessionRef,
    ) -> BoxFuture<'a, Result<NativeControlBackend, CodexBackendRefusal>> {
        Box::pin(async move { self.servers()?.running_with(account, session).await })
    }
    fn start_for<'a>(
        &'a self,
        account: uuid::Uuid,
        session: &'a SessionRef,
    ) -> BoxFuture<'a, Result<NativeControlBackend, CodexBackendRefusal>> {
        Box::pin(async move { self.servers()?.start_for(account, session).await })
    }
    fn catalogues(&self) -> BoxFuture<'_, io::Result<Vec<CodexCatalogue>>> {
        Box::pin(async move {
            let servers = self.servers().map_err(io::Error::other)?;
            servers.catalogues().await
        })
    }
}

/// This Mac has no enrolled owner. A saved session of an account still never goes to the
/// owner's own Codex.
struct NobodysAccounts;

const NOBODY: &str = "this session belongs to a Codex account, and this Mac has no owner in Switchboard. Enroll it first";

impl CodexAccountServers for NobodysAccounts {
    fn running(&self, _: uuid::Uuid) -> Result<NativeControlBackend, CodexBackendRefusal> {
        Err(CodexBackendRefusal::Account(NOBODY.to_owned()))
    }
    fn running_with<'a>(
        &'a self,
        account: uuid::Uuid,
        _: &'a SessionRef,
    ) -> BoxFuture<'a, Result<NativeControlBackend, CodexBackendRefusal>> {
        Box::pin(std::future::ready(self.running(account)))
    }
    fn start_for<'a>(
        &'a self,
        account: uuid::Uuid,
        _: &'a SessionRef,
    ) -> BoxFuture<'a, Result<NativeControlBackend, CodexBackendRefusal>> {
        Box::pin(std::future::ready(self.running(account)))
    }
    fn catalogues(&self) -> BoxFuture<'_, io::Result<Vec<CodexCatalogue>>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }
}
