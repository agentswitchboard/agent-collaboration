//! A provider refusal outlives optimistic status probes. Only a saved sign-in
//! can release it, and a retired door cannot refuse the new credentials.
use super::{
    AccountAdapterRegistry, AccountController, AccountProfileId, AccountProfileStorePort,
    AccountRouterHookPort, AdapterPortError, Event, PrincipalHealth, Reason, SelectionCandidate,
    SessionPinStorePort,
};
use switchboard_account_contracts::{AccountProfile, DoorEpoch};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Login {
    #[default]
    Clear,
    ProbeLost,
    Refused,
}

#[derive(Default)]
pub(super) struct LoginState {
    door: Option<DoorEpoch>,
    login: Login,
    sign_ins: u64,
}

impl<
    Store: AccountProfileStorePort,
    Pins: SessionPinStorePort,
    Hooks: AccountRouterHookPort,
    Adapters: AccountAdapterRegistry,
> AccountController<Store, Pins, Hooks, Adapters>
{
    pub fn door_ready(&self, id: AccountProfileId, epoch: DoorEpoch) {
        self.logins
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(id)
            .or_default()
            .door = Some(epoch);
    }

    /// Capture the credential generation before sending work to the provider.
    pub fn sign_in_count(&self, id: AccountProfileId) -> u64 {
        self.logins
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&id)
            .map_or(0, |state| state.sign_ins)
    }

    pub async fn login_refused(
        &self,
        id: AccountProfileId,
        epoch: DoorEpoch,
        sign_ins: u64,
    ) -> Result<Option<String>, AdapterPortError> {
        let profile = self
            .store
            .load_profile(id)
            .await?
            .ok_or(AdapterPortError::Unavailable)?;
        let changed = {
            let mut states = self
                .logins
                .lock()
                .map_err(|_| AdapterPortError::Unavailable)?;
            let state = states.entry(id).or_default();
            if state.door != Some(epoch) || state.sign_ins != sign_ins {
                return Ok(None);
            }
            let previous = std::mem::replace(&mut state.login, Login::Refused);
            previous == Login::Clear
        };
        if changed {
            self.notify_login(&profile, true).await;
        }
        Ok(Some(crate::exhaustion_notice::account_refusal(
            &profile.label,
            Reason::ReauthRequired,
            None,
            None,
            true,
        )))
    }

    pub async fn sign_in_saved(&self, profile: &AccountProfile) {
        let previous = {
            let mut states = self
                .logins
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let state = states.entry(profile.profile_id).or_default();
            state.sign_ins += 1;
            std::mem::replace(&mut state.login, Login::Clear)
        };
        // How the reads with the login before went says nothing about this one.
        self.health
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .login_changed(profile.profile_id);
        // A verified save is evidence for the principal, not for liveness
        // or quota. Preserve the last observations of those independent facts.
        // An account without an observation is shown as signed in through `sign_ins`;
        // an entry here would let a turn go out without the first check.
        if let Some(cached) = self
            .runtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_mut(&profile.profile_id)
        {
            cached.status.principal = PrincipalHealth::Authenticated;
        }
        if previous != Login::Clear {
            self.notify_login(profile, false).await;
        }
    }

    pub(super) fn apply_login_refusal(
        &self,
        candidate: &mut SelectionCandidate,
    ) -> Result<(), AdapterPortError> {
        if self
            .logins
            .lock()
            .map_err(|_| AdapterPortError::Unavailable)?
            .get(&candidate.profile_id)
            .is_some_and(|s| {
                s.login == Login::Refused
                    || (s.login == Login::ProbeLost
                        && candidate.principal == PrincipalHealth::Authenticated)
            })
        {
            candidate.principal = PrincipalHealth::ReauthRequired;
        }
        Ok(())
    }

    pub(super) async fn observe_login(
        &self,
        profile: &AccountProfile,
        probe: PrincipalHealth,
    ) -> Result<PrincipalHealth, AdapterPortError> {
        let (before, after) = {
            let mut states = self
                .logins
                .lock()
                .map_err(|_| AdapterPortError::Unavailable)?;
            let state = states.entry(profile.profile_id).or_default();
            let before = state.login;
            if before != Login::Refused {
                if probe == PrincipalHealth::ReauthRequired {
                    state.login = Login::ProbeLost
                } else if probe == PrincipalHealth::Authenticated {
                    state.login = Login::Clear
                }
            }
            (before, state.login)
        };
        if before != after {
            self.notify_login(profile, after != Login::Clear).await;
        }
        Ok(if after == Login::Refused {
            PrincipalHealth::ReauthRequired
        } else {
            probe
        })
    }

    async fn notify_login(&self, profile: &AccountProfile, needs_login: bool) {
        let harness = profile.harness;
        let profile_id = profile.profile_id;
        let event = if needs_login {
            Event::AccountNeedsSignIn {
                harness,
                profile_id,
                label: profile.label.clone(),
                reason: Reason::ReauthRequired,
            }
        } else {
            Event::AccountSignedIn {
                harness,
                profile_id,
            }
        };
        if let Some(wake) = self.quota_changed.get() {
            wake();
        }
        let _ = self.hooks.emit(event).await;
    }
}
