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
    pub(super) service_id: &'a UuidIdentity,
    pub(super) provider_store: Option<&'a Arc<Mutex<ProviderOperationStore>>>,
    pub(super) clock: Arc<dyn router_clock::RuntimeClock>,
    /// The global Claude executable the boot Claude worker binds, when one is
    /// configured: account sign-in probes run the same one.
    pub(super) claude_cli: Option<std::path::PathBuf>,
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
    let runtime = crate::harness_accounts_composition::compose_host_accounts(
        inputs.root,
        inputs.codex_home,
        inputs.clock,
        pins,
        notices.clone(),
        inputs.claude_cli,
    )
    .await?;
    Ok(StartupAccounts {
        runtime,
        notices,
        owner,
    })
}
