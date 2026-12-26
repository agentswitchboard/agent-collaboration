//! Compose the account link only for the enrollment that supplied the account runtime.
use crate::{HarnessAccountsRuntime, harness_accounts_antigravity_compose::RuntimeClockPort};
use antigravity_account_adapter::AntigravityAdapterError;
use claude_account_adapter::ClaudeAdapterError;
use codex_account_adapter::{CodexAdapterError, CodexDeviceLogin, CodexHomeManager};
use futures_util::future::BoxFuture;
use router_clock::RuntimeClock;
use std::{
    io,
    path::Path,
    sync::{Arc, Weak},
    time::Duration,
};
use switchboard_account_contracts::{
    AccountHarnessKind as Kind, AccountPoolStatusSnapshot, AccountProfile, AuthProbeResult,
    CeremonyId, OnboardingChallenge, SessionPinStorePort,
};
use switchboard_credential_custody::{
    HarnessToken, MachineHandoffKeyCustody, OnboardingSecretPlaintext,
};
use switchboard_credentials_store::{
    CREDENTIALS_DATABASE, MachineEnrollmentMetadataRow, StoredEnrollmentRowMetadata,
    read_machine_enrollment_row,
};
use switchboard_harness_account_link::{
    AccountEnrollment, AccountLink, Failure, OnboardingMethod as Method, PoolRequest,
    ProfileSignIn, SignInPrompt, SignInResult, SignInSession, Started, WorkspaceResults,
};
use switchboard_session_events::{ProviderSessionEventHub, SessionCommandListObserver};
use switchboard_session_store_contracts::ProviderRegistrationState;
use tokio_util::sync::CancellationToken;
use workspace_ids::{PersonId, SessionRef};

pub(super) async fn compose(
    accounts: Option<(Arc<HarnessAccountsRuntime>, PersonId)>,
    root: &Path,
    clock: Arc<dyn RuntimeClock>,
    hub: Option<&Arc<ProviderSessionEventHub>>,
    shutdown: CancellationToken,
    tasks: &mut tokio::task::JoinSet<io::Result<()>>,
) -> io::Result<Option<Arc<AccountLink>>> {
    let Some((runtime, owner)) = accounts else {
        return Ok(None);
    };
    let MachineEnrollmentMetadataRow::Found {
        machine_id,
        enrollment:
            StoredEnrollmentRowMetadata::Active {
                organization_id,
                enrollment_id,
                owner_person_id: Some(stored),
                ..
            },
    } = read_machine_enrollment_row(&root.join(CREDENTIALS_DATABASE))
        .await
        .map_err(io::Error::other)?
    else {
        return Ok(None);
    };
    if machine_id != runtime.pins.machine || owner != stored {
        return Err(io::Error::other(
            "account enrollment changed during startup",
        ));
    }
    let backend = runtime.link_custody.backend.clone();
    let store = runtime.link_custody.store;
    let key = tokio::task::spawn_blocking(move || {
        MachineHandoffKeyCustody::new(backend.as_ref(), store).load_or_create()
    })
    .await
    .map_err(io::Error::other)?
    .map_err(io::Error::other)?;
    let ports = Ports {
        runtime: runtime.clone(),
        clock: clock.clone(),
    };
    let link = Arc::new(AccountLink::new(
        Arc::new(ports),
        AccountEnrollment {
            machine: machine_id,
            owner,
            organization_id,
            enrollment_id,
        },
        root.to_owned(),
        Arc::new(key),
        clock,
        crate::harness_accounts_composition::entropy,
    ));
    let weak = Arc::downgrade(&link);
    runtime
        .account_link
        .set(weak.clone())
        .map_err(|_| io::Error::other("account link already installed"))?;
    runtime.controller().observe_quota_changes(move || {
        if let Some(link) = weak.upgrade() {
            link.changed();
        }
    });
    if let Some(hub) = hub {
        install_commands(hub, runtime, Arc::downgrade(&link), shutdown, tasks)?;
    }
    Ok(Some(link))
}

#[path = "account_commands.rs"]
mod account_commands;
use account_commands::install_commands;

#[derive(Clone)]
struct Ports {
    runtime: Arc<HarnessAccountsRuntime>,
    clock: Arc<dyn RuntimeClock>,
}
enum Login {
    Device(Box<CodexDeviceLogin>),
    Claude(Box<claude_account_adapter::ClaudeBrowserLogin>),
    Antigravity(Box<antigravity_account_adapter::AntigravityBrowserLogin>),
    Credential,
}
struct Session {
    ports: Ports,
    profile: AccountProfile,
    login: Login,
}
fn codex(error: CodexAdapterError) -> Failure {
    if matches!(error, CodexAdapterError::Busy(_)) {
        Failure::Busy
    } else {
        Failure::Start
    }
}
fn claude(error: ClaudeAdapterError) -> Failure {
    if matches!(error, ClaudeAdapterError::Busy(_)) {
        Failure::Busy
    } else if matches!(error, ClaudeAdapterError::Custody(_)) {
        Failure::Custody
    } else {
        Failure::Start
    }
}
fn agy(error: AntigravityAdapterError) -> Failure {
    if matches!(error, AntigravityAdapterError::Busy(_)) {
        Failure::Busy
    } else if matches!(error, AntigravityAdapterError::Custody(_)) {
        Failure::Custody
    } else {
        Failure::Start
    }
}

impl ProfileSignIn for Ports {
    fn mark_new_sign_in(&self, profile: &AccountProfile) -> Result<(), Failure> {
        if profile.harness == Kind::Claude {
            self.runtime
                .claude
                .adapter()
                .homes()
                .mark_unsaved_sign_in(profile)
                .map_err(claude)?;
        }
        Ok(())
    }
    fn clear_new_sign_in(&self, profile: &AccountProfile) -> Result<(), Failure> {
        if profile.harness == Kind::Claude {
            self.runtime
                .claude
                .adapter()
                .homes()
                .clear_unsaved_sign_in(profile.profile_id)
                .map_err(claude)?;
        }
        Ok(())
    }
    fn sign_in_saved<'a>(&'a self, profile: &'a AccountProfile) -> BoxFuture<'a, ()> {
        Box::pin(self.runtime.controller().sign_in_saved(profile))
    }
    fn store(&self) -> &switchboard_account_store::AccountStore {
        self.runtime.controller().store()
    }
    fn snapshot<'a>(
        &'a self,
        request: PoolRequest<'a>,
        refresh: bool,
    ) -> BoxFuture<'a, Result<AccountPoolStatusSnapshot, Failure>> {
        Box::pin(async move {
            if refresh {
                self.runtime
                    .controller()
                    .refresh_pool(&request)
                    .await
                    .map_err(|_| Failure::Sync)?;
            }
            self.runtime
                .pool_status_snapshot(request.scope, request.requester, None)
                .await
                .map_err(|_| Failure::Sync)
        })
    }
    fn start(
        &self,
        profile: AccountProfile,
        method: Method,
        id: CeremonyId,
    ) -> BoxFuture<'static, Started> {
        let ports = self.clone();
        Box::pin(async move {
            let runtime = &ports.runtime;
            let (prompt, login) = match (profile.harness, method) {
                (Kind::Codex, Method::DeviceCode) => {
                    let (session, challenge) = CodexDeviceLogin::start(
                        runtime.homes.clone(),
                        profile.clone(),
                        runtime.codex_login_executable.clone(),
                        ports.clock.clone(),
                        id,
                        Duration::from_secs(900),
                    )
                    .await
                    .map_err(codex)?;
                    let OnboardingChallenge::DeviceCode {
                        verification_uri,
                        user_code,
                        ..
                    } = challenge
                    else {
                        return Err(Failure::Start);
                    };
                    (
                        SignInPrompt::Device {
                            uri: verification_uri,
                            code: user_code,
                        },
                        Login::Device(Box::new(session)),
                    )
                }
                (Kind::Claude, Method::BrowserCodePaste) => {
                    let session = runtime
                        .claude
                        .adapter()
                        .start_browser_login(&profile)
                        .await
                        .map_err(claude)?;
                    (
                        SignInPrompt::Browser(session.authorization_uri.clone()),
                        Login::Claude(Box::new(session)),
                    )
                }
                (Kind::Antigravity, Method::BrowserCodePaste) => {
                    let session = runtime
                        .antigravity
                        .adapter()
                        .start_browser_login(&profile)
                        .await
                        .map_err(agy)?;
                    (
                        SignInPrompt::Browser(session.authorization_uri.clone()),
                        Login::Antigravity(Box::new(session)),
                    )
                }
                (Kind::Claude, Method::SetupToken)
                | (Kind::Codex | Kind::Claude | Kind::Antigravity, Method::NativeApiKey) => {
                    (SignInPrompt::Credential, Login::Credential)
                }
                _ => return Err(Failure::UnsupportedMethod),
            };
            Ok((
                prompt,
                Box::new(Session {
                    ports,
                    profile,
                    login,
                }) as Box<dyn SignInSession>,
            ))
        })
    }
    fn discard(&self, profile: AccountProfile) -> BoxFuture<'static, Result<(), Failure>> {
        let ports = self.clone();
        Box::pin(async move {
            let runtime = &ports.runtime;
            match profile.harness {
                Kind::Claude => runtime
                    .claude
                    .adapter()
                    .discard_new_profile(&profile, ports.store())
                    .await
                    .map_err(claude),
                Kind::Antigravity => runtime
                    .antigravity
                    .adapter()
                    .discard_new_profile(&profile, ports.store())
                    .await
                    .map_err(agy),
                Kind::Codex => runtime
                    .homes
                    .discard_new_profile(
                        &profile,
                        ports.store(),
                        ports.clock.as_ref(),
                        runtime.link_custody.backend.as_ref(),
                    )
                    .await
                    .map_err(codex),
                Kind::GrokBuild | Kind::Cursor => Err(Failure::UnsupportedHarness),
            }
        })
    }
    fn sync(
        &self,
        profile: AccountProfile,
    ) -> BoxFuture<'static, Result<WorkspaceResults, Failure>> {
        let ports = self.clone();
        Box::pin(async move {
            let runtime = &ports.runtime;
            match profile.harness {
                Kind::Claude => runtime
                    .claude
                    .adapter()
                    .homes()
                    .sync_profile_with_retry(
                        &profile,
                        switchboard_account_contracts::WaitEnd::OneMinute,
                        ports.clock.as_ref(),
                    )
                    .await
                    .map(|r| r.workspaces)
                    .map_err(claude),
                Kind::Antigravity => runtime
                    .antigravity
                    .adapter()
                    .homes()
                    .sync_profile_with_retry(
                        &profile,
                        switchboard_account_contracts::WaitEnd::OneMinute,
                        &RuntimeClockPort(ports.clock.clone()),
                    )
                    .await
                    .map(|r| r.workspaces)
                    .map_err(agy),
                Kind::Codex => runtime
                    .homes
                    .sync_profile_with_retry(
                        &profile,
                        switchboard_account_contracts::WaitEnd::OneMinute,
                        ports.clock.as_ref(),
                    )
                    .await
                    .map(|r| r.workspaces)
                    .map_err(codex),
                Kind::GrokBuild | Kind::Cursor => Err(Failure::UnsupportedHarness),
            }
        })
    }
}

/// Runs `change` while no worker uses the account's login. The sign-in may be cancelled
/// for as long as it waits for running work. Once `change` runs, it ends itself.
async fn while_no_worker_runs<T: Send>(
    runtime: &HarnessAccountsRuntime,
    profile: &AccountProfile,
    stop: &CancellationToken,
    change: impl Future<Output = Result<T, Failure>> + Send,
) -> Result<T, Failure> {
    let slot = match profile.harness {
        Kind::Claude => &runtime.claude_login_changes,
        Kind::Antigravity => &runtime.antigravity_login_changes,
        // A Codex account has no worker of its own yet.
        Kind::Codex | Kind::Cursor | Kind::GrokBuild => return change.await,
    };
    let changing = CancellationToken::new();
    let changed = slot.change(profile.profile_id, async {
        changing.cancel();
        change.await
    });
    let cancelled = async {
        stop.cancelled().await;
        if changing.is_cancelled() {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        biased;
        () = cancelled => Err(Failure::Rejected),
        changed = changed => changed.map_err(|error| {
            tracing::warn!(%error, "the login of an account was not changed");
            Failure::Rejected
        })?,
    }
}

impl SignInSession for Session {
    fn cancel(self: Box<Self>) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            match self.login {
                Login::Device(child) => {
                    let _ = child.cancel().await;
                }
                Login::Claude(child) => {
                    let _ = child.cancel().await;
                }
                Login::Antigravity(child) => {
                    let _ = child.cancel().await;
                }
                Login::Credential => {}
            }
        })
    }
    fn finish(
        self: Box<Self>,
        secret: Option<OnboardingSecretPlaintext>,
        stop: CancellationToken,
    ) -> BoxFuture<'static, Result<SignInResult, Failure>> {
        Box::pin(async move {
            let Session {
                ports,
                profile,
                login,
            } = *self;
            let runtime = &ports.runtime;
            let profile = &profile;
            let code = || {
                secret
                    .as_ref()
                    .map(|s| s.expose_secret())
                    .ok_or(Failure::Rejected)
            };
            let work = async {
                let mut restore = None;
                match login {
                    Login::Device(child) => {
                        return child
                            .finish_until(stop.cancelled())
                            .await
                            .map(|probe| (probe, None, None))
                            .map_err(|_| Failure::Rejected);
                    }
                    Login::Claude(child) => child
                        .finish_until(code()?, stop.cancelled())
                        .await
                        .map_err(|_| Failure::Rejected)?,
                    Login::Antigravity(child) => child
                        .finish_until(code()?, stop.cancelled())
                        .await
                        .map_err(|_| Failure::Rejected)?,
                    Login::Credential => {
                        if profile.harness == Kind::Codex {
                            let guard = runtime
                                .homes
                                .login_with_api_key_until(
                                    profile,
                                    &runtime.codex_login_executable,
                                    code()?,
                                    ports.clock.as_ref(),
                                    stop.cancelled(),
                                )
                                .await
                                .map_err(codex)?;
                            return CodexHomeManager::confirm_api_key_sign_in(profile)
                                .map(|probe| (probe, Some(guard), None))
                                .map_err(|_| Failure::Unconfirmed);
                        }
                        let token = HarnessToken::copy_from(code()?).ok_or(Failure::Rejected)?;
                        let seal = async {
                            if profile.harness == Kind::Claude {
                                runtime
                                    .claude
                                    .adapter()
                                    .sign_in_with_credential(profile, &token)
                                    .await
                                    .map_err(claude)
                            } else {
                                runtime
                                    .antigravity
                                    .adapter()
                                    .sign_in_with_credential(profile, &token)
                                    .await
                                    .map_err(agy)
                            }
                        };
                        restore = Some(tokio::select! {
                            biased;
                            () = stop.cancelled() => return Err(Failure::Rejected),
                            result = seal => result?,
                        });
                    }
                }
                let confirm = async {
                    match profile.harness {
                        Kind::Claude => runtime
                            .claude
                            .adapter()
                            .probe_auth_status(profile)
                            .await
                            .map_err(claude),
                        Kind::Antigravity => runtime
                            .antigravity
                            .adapter()
                            .probe_auth_status(profile)
                            .await
                            .map_err(agy),
                        _ => Err(Failure::UnsupportedHarness),
                    }
                };
                tokio::select! {biased; ()=stop.cancelled()=>Err(Failure::Rejected),result=confirm=>result.map(|probe|(probe,None,restore))}
            };
            let (probe, guard, restore) =
                Box::pin(while_no_worker_runs(runtime, profile, &stop, work)).await?;
            match probe {
                AuthProbeResult::Authenticated { local_digest, .. } => Ok(SignInResult {
                    principal: local_digest,
                    restore,
                    save_guard: {
                        let account = profile.clone();
                        Box::pin(async move {
                            if guard.is_some() {
                                return Ok(guard);
                            }
                            let guard = match account.harness {
                                Kind::Codex => ports
                                    .runtime
                                    .homes
                                    .lock_for_save(&account, ports.clock.as_ref())
                                    .await
                                    .map_err(codex)?,
                                Kind::Claude => ports
                                    .runtime
                                    .claude
                                    .adapter()
                                    .lock_verified_profile(&account)
                                    .await
                                    .map_err(claude)?,
                                Kind::Antigravity => ports
                                    .runtime
                                    .antigravity
                                    .adapter()
                                    .lock_verified_profile(&account)
                                    .await
                                    .map_err(agy)?,
                                Kind::Cursor | Kind::GrokBuild => {
                                    return Err(Failure::UnsupportedHarness);
                                }
                            };
                            Ok(Some(guard))
                        })
                    },
                }),
                AuthProbeResult::PrincipalMismatch { .. } => Err(Failure::Mismatch),
                _ => Err(Failure::Unconfirmed),
            }
        })
    }
}
