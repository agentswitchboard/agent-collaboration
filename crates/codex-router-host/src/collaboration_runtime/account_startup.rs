//! The opt-in account runtime, composed before the providers start so a managed
//! harness can launch under an account. Its notices go through a bridge attached
//! once the delivery routes exist.
use crate::{HarnessAccountsRuntime, harness_accounts_composition::StartupNoticeBridge};
use collaboration_protocol::UuidIdentity;
use std::{io, path::Path, sync::Arc};
use switchboard_credentials_store::{
    CREDENTIALS_DATABASE, MachineEnrollmentMetadataRow, StoredEnrollmentRowMetadata,
    read_machine_enrollment_row,
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use workspace_ids::{MachineId, PersonId};

pub(super) struct StartupAccounts {
    pub(super) runtime: Arc<HarnessAccountsRuntime>,
    pub(super) notices: Arc<StartupNoticeBridge>,
    /// The enrolled owner whose accounts the boot workers may run under.
    pub(super) owner: Option<PersonId>,
}

pub(super) struct StartupAccountInputs<'a> {
    pub(super) root: &'a Path,
    pub(super) codex_home: &'a Path,
    pub(super) router: switchboard_harness_baseline::RouterEndpoints,
    pub(super) service_id: &'a UuidIdentity,
    pub(super) provider_store: Option<&'a Arc<Mutex<ProviderOperationStore>>>,
    pub(super) clock: Arc<dyn router_clock::RuntimeClock>,
    /// The executables the boot Claude and Cursor workers bind: account sign-in
    /// probes run the same ones.
    pub(super) cli: crate::HarnessCliPaths,
    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    pub(super) account_executables: Option<(std::path::PathBuf, std::path::PathBuf)>,
    /// An isolated fixture's stand-in machine and owner when this Mac is not
    /// enrolled; `None` outside fixtures without session authentication.
    pub(super) unenrolled_fixture: Option<(MachineId, Option<PersonId>)>,
}

/// The enrolled machine and its owner. Account routing needs an enrolled machine;
/// an isolated fixture without session authentication stands in with its service id.
async fn enrolled_owner(
    inputs: &StartupAccountInputs<'_>,
) -> io::Result<(MachineId, Option<PersonId>)> {
    let row = read_machine_enrollment_row(&inputs.root.join(CREDENTIALS_DATABASE))
        .await
        .map_err(io::Error::other)?;
    if let MachineEnrollmentMetadataRow::Found {
        machine_id,
        enrollment: StoredEnrollmentRowMetadata::Active {
            owner_person_id, ..
        },
    } = row
    {
        return Ok((machine_id, owner_person_id));
    }
    inputs
        .unenrolled_fixture
        .clone()
        .ok_or_else(|| io::Error::other("account routing requires an enrolled machine"))
}

pub(super) async fn compose_startup_accounts(
    inputs: StartupAccountInputs<'_>,
) -> io::Result<StartupAccounts> {
    let (machine, owner) = enrolled_owner(&inputs).await?;
    let pins = crate::ProviderSessionAccountPinStore::new(
        inputs
            .provider_store
            .cloned()
            .ok_or_else(|| io::Error::other("missing session pin store"))?,
        inputs.service_id.clone(),
        machine,
    );
    let notices = Arc::new(StartupNoticeBridge::default());
    let cli = inputs.cli;
    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    let cli = if let Some((claude, _)) = &inputs.account_executables {
        crate::HarnessCliPaths {
            claude: Some(claude.clone()),
            ..cli
        }
    } else {
        cli
    };
    let runtime = crate::harness_accounts_composition::compose_host_accounts(
        inputs.root,
        &crate::HarnessDefaultHomes::beside_codex_home(inputs.codex_home)?
            .with_router(inputs.router),
        inputs.clock,
        pins,
        notices.clone(),
        cli,
    )
    .await?;
    let store = runtime.controller().store();
    let organization_accounts = store
        .count_organization_accounts(None)
        .await
        .map_err(io::Error::other)?;
    if organization_accounts > 0 {
        tracing::info!(
            organization_accounts,
            "Organization accounts are kept on this Mac but unused because Switchboard has no organization accounts"
        );
    }
    let unreadable = store
        .account_inventory(None)
        .await
        .map_err(io::Error::other)?
        .unreadable_ids;
    if !unreadable.is_empty() {
        tracing::warn!(count = unreadable.len(), ids = ?unreadable, "Unreadable account records on this Mac are unused");
    }
    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    if let Some((_, agy)) = inputs.account_executables {
        runtime
            .antigravity
            .adapter()
            .bind_provider_executable(agy)
            .map_err(io::Error::other)?;
    }
    Ok(StartupAccounts {
        runtime,
        notices,
        owner,
    })
}
