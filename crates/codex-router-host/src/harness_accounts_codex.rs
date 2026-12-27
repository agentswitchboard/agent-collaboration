//! Codex accounts as the shared account calls and their own servers need them.
use crate::{
    HarnessAccountsError, HarnessAccountsRuntime, codex_account_doors::CodexDoors,
    harness_accounts_managed::ManagedHarness,
};
use codex_account_adapter::{
    CodexAdapterError, CodexLaunchSpec, LockedProfileHome, ProfileHomeSpec, RuntimeState,
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    AccountRouterHookPort, DoorEpoch, LaunchMode, PersonId,
};
use switchboard_account_controller::{AccountAdapterRegistry, ControllerError};
use workspace_ids::SessionRef;

impl ManagedHarness for CodexDoors {
    const KIND: AccountHarnessKind = AccountHarnessKind::Codex;
    /// Codex names the limits of an account itself, and none of them by a model's name.
    fn model_limit(_: Option<&str>) -> Option<&'static str> {
        None
    }
    fn active_sessions(&self) -> Result<Vec<SessionRef>, HarnessAccountsError> {
        Ok(self.owner()?.active_sessions())
    }
    fn check_live(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), HarnessAccountsError> {
        Ok(self.owner()?.validate_prompt_dispatch(session, id, epoch)?)
    }
    /// A check of a Codex account starts its server, and waits out the pauses there. Whoever
    /// hears afterwards that it did not start waits for nothing more.
    fn crash_pause_ends_at_ms(
        &self,
        _: AccountProfileId,
    ) -> Result<Option<i64>, HarnessAccountsError> {
        Ok(None)
    }
}

impl<R: AccountAdapterRegistry, H: AccountRouterHookPort> HarnessAccountsRuntime<R, H> {
    /// The owner's Codex account with this id.
    async fn codex_account(
        &self,
        owner: &PersonId,
        id: AccountProfileId,
    ) -> Result<AccountProfile, HarnessAccountsError> {
        let profile = self.controller().store().load_profile(id).await?;
        Ok(profile
            .filter(|profile| {
                profile.harness == AccountHarnessKind::Codex && &profile.owner_person_id == owner
            })
            .ok_or(ControllerError::OutsideScope)?)
    }

    /// The account's folder, brought up to date and locked for a server that starts now.
    pub(crate) async fn prepare_codex_home(
        &self,
        owner: &PersonId,
        id: AccountProfileId,
    ) -> Result<LockedProfileHome, HarnessAccountsError> {
        let account = self.codex_account(owner, id).await?;
        Ok(self.codex.prepare_for_launch(&account).await?)
    }

    /// Open the account's door for one start. It waits in Starting until that start is
    /// confirmed or failed.
    pub(crate) fn begin_codex_start(
        &self,
        home: &ProfileHomeSpec,
    ) -> Result<CodexLaunchSpec, CodexAdapterError> {
        let epoch = self.codex_doors.owner()?.start_door(home)?;
        let launch = self.codex.launch_prepared(home, epoch, LaunchMode::Create);
        if launch.is_err() {
            self.codex_doors
                .owner()?
                .fail_door_start(home.profile_id, epoch)?;
        }
        launch
    }

    /// The server of the account is ready: its door serves on this epoch.
    pub(crate) fn confirm_codex_server_ready(
        &self,
        id: AccountProfileId,
        launch: &CodexLaunchSpec,
    ) -> Result<(), CodexAdapterError> {
        self.codex_doors.owner()?.confirm_startup(id, launch)?;
        self.controller().door_ready(id, launch.door_epoch);
        Ok(())
    }

    pub fn codex_door_state(
        &self,
        id: AccountProfileId,
    ) -> Result<Option<RuntimeState>, CodexAdapterError> {
        Ok(self.codex_doors.owner()?.door_state(id))
    }
}
