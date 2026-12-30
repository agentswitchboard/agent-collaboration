//! Reuses the saved access token, or spends the saved single-use refresh token
//! for a new one while holding the item's cross-process refresh lock.
//!
//! The refresh runs as the coordinator's detached flight. A caller that times out or
//! goes away leaves it running, so the successor Sign-in issued still gets saved.

use std::sync::Arc;

use reqwest::Client;
use router_clock::{ClockInstant, RuntimeClock, timeout_at};
use zeroize::Zeroizing;

use crate::{
    FleetCredentialError, FleetCredentialStore, FleetTarget, PersonLinkError, RefreshUncertainty,
    TokenExchangeError, clock_uuid,
    dpop_proof::{DpopKey, ProofRequest},
    fleet_credential::{
        AccessDemand, CachedFleetAccess, FleetAccessGrant, StoredFleetCredential, decode_item,
        encode_item, encode_login, exchange_token, load_item,
    },
    refresh_coordinator::{
        FlightAdmission, FlightOutcome, KeychainStep, KeychainStepFailure, RefreshCoordinator,
        RefreshFlight,
    },
    refresh_lock::{RefreshLockGuard, acquire_refresh_lock},
};

/// The login one client uses, and where its refresh token is spent.
#[derive(Clone)]
pub(crate) struct FleetLogin {
    pub(crate) http: Client,
    pub(crate) target: Arc<FleetTarget>,
    pub(crate) store: Arc<dyn FleetCredentialStore>,
    pub(crate) clock: Arc<dyn RuntimeClock>,
}

/// `deadline` bounds this caller's wait. The refresh itself runs on the coordinator's budget.
pub(crate) async fn fleet_access(
    login: &FleetLogin,
    coordinator: &RefreshCoordinator,
    deadline: ClockInstant,
    demand: AccessDemand,
) -> Result<Arc<FleetAccessGrant>, PersonLinkError> {
    let clock = login.clock.as_ref();
    loop {
        if let Some(grant) = saved_access(login.store.clone(), clock, &demand).await? {
            return Ok(Arc::new(grant));
        }
        if clock.monotonic_now() >= deadline {
            return Err(PersonLinkError::Deadline);
        }
        let admission = coordinator.admit_or_join(&login.clock, demand.clone(), |flight| {
            refresh_saved_login(login.clone(), demand.clone(), flight)
        })?;
        match admission {
            FlightAdmission::Answers(wait) => return wait.settled(clock, deadline).await?,
            FlightAdmission::MustSettleFirst(wait) => {
                // The other demand's outcome is not this caller's answer; the saved login is.
                drop(wait.settled(clock, deadline).await?);
            }
        }
    }
}

/// The lock-free read: a saved access token the caller accepts, or `None` to refresh.
async fn saved_access(
    store: Arc<dyn FleetCredentialStore>,
    clock: &dyn RuntimeClock,
    demand: &AccessDemand,
) -> Result<Option<FleetAccessGrant>, PersonLinkError> {
    let Some(loaded) = load_item(store).await? else {
        return Ok(None);
    };
    match decode_item(&loaded) {
        Ok(StoredFleetCredential::Ready {
            private_key,
            access,
            ..
        }) if demand.accepts(&access, clock) => Ok(Some(FleetAccessGrant::new(
            access,
            DpopKey::import(&private_key)?,
        ))),
        _ => Ok(None),
    }
}

/// One detached flight, from the lock to the saved successor.
async fn refresh_saved_login(
    login: FleetLogin,
    demand: AccessDemand,
    mut flight: RefreshFlight,
) -> FlightOutcome {
    flight.wait_for_late_keychain_call().await?;
    // Another process may hold the lock mid-refresh with its marker saved. Waiting
    // here and reading again lets this process use that refresh's successor.
    let lock = Arc::new(
        acquire_refresh_lock(
            login.store.refresh_lock_path(),
            flight.clock(),
            flight.deadline(),
        )
        .await?,
    );
    let store = login.store.clone();
    let loaded = flight
        .run_keychain_step(KeychainStep::LoadCredential, &lock, move || store.load())
        .await
        .map_err(|failure| match failure {
            KeychainStepFailure::TimedOut => PersonLinkError::Deadline,
            KeychainStepFailure::NoAnswer => FleetCredentialError::Read.into(),
        })??
        .ok_or(FleetCredentialError::Missing)?;
    let StoredFleetCredential::Ready {
        private_key,
        refresh_token,
        access,
    } = decode_item(&loaded)?
    else {
        // Nobody holds the lock, so this marker is a refresh that may have spent the token.
        return Err(FleetCredentialError::SignInAgain(RefreshUncertainty::NoSavedSuccessor).into());
    };
    let key = DpopKey::import(&private_key)?;
    if demand.accepts(&access, flight.clock()) {
        return Ok(Arc::new(FleetAccessGrant::new(access, key)));
    }
    refresh_while_locked(
        &login,
        &flight,
        &lock,
        SavedLogin {
            loaded,
            private_key,
            refresh_token,
            key,
        },
    )
    .await
    .map(Arc::new)
}

struct SavedLogin {
    loaded: Zeroizing<Vec<u8>>,
    private_key: Zeroizing<String>,
    refresh_token: Zeroizing<String>,
    key: DpopKey,
}

async fn refresh_while_locked(
    login: &FleetLogin,
    flight: &RefreshFlight,
    lock: &Arc<RefreshLockGuard>,
    saved: SavedLogin,
) -> Result<FleetAccessGrant, PersonLinkError> {
    let SavedLogin {
        loaded,
        private_key,
        refresh_token,
        key,
    } = saved;
    let (clock, deadline) = (flight.clock(), flight.deadline());
    let proof = key.proof(
        ProofRequest::TokenEndpoint,
        &login.target.token_url(),
        clock,
    )?;
    let thumbprint = key.thumbprint()?;
    if clock.monotonic_now() >= deadline {
        return Err(PersonLinkError::Deadline);
    }

    // Only the process that installs this marker may send the predecessor or save its successor.
    let marker = encode_item(&StoredFleetCredential::LoginRequired {
        refresh_attempt: clock_uuid(clock.now().unix_millis()),
    })?;
    let save = |step, expected, replacement| {
        save_while_locked(login, flight, lock, step, expected, replacement)
    };
    save(
        KeychainStep::MarkLoginRequired,
        loaded.clone(),
        marker.clone(),
    )
    .await
    .map_err(|failure| match failure {
        // Nothing was sent. The next flight waits for this save and reads what it left.
        SaveFailure::TimedOut => PersonLinkError::Deadline,
        SaveFailure::Refused(error) => error.into(),
    })?;

    let exchanged = timeout_at(
        clock,
        deadline,
        exchange_token(
            &login.http,
            &login.target,
            &refresh_token,
            proof,
            &thumbprint,
        ),
    )
    .await;
    let tokens = match exchanged {
        Ok(Ok(tokens)) => tokens,
        Ok(Err(TokenExchangeError::Unreached)) => {
            // No request byte left this process, so the predecessor is still unspent.
            save(KeychainStep::RestoreUnspentLogin, marker, loaded)
                .await
                .map_err(|failure| match failure {
                    SaveFailure::TimedOut => FleetCredentialError::Save,
                    SaveFailure::Refused(_) => {
                        FleetCredentialError::SignInAgain(RefreshUncertainty::Save)
                    }
                })?;
            return Err(FleetCredentialError::Exchange(TokenExchangeError::Unreached).into());
        }
        Ok(Err(error)) => {
            return Err(
                FleetCredentialError::SignInAgain(RefreshUncertainty::Exchange(error)).into(),
            );
        }
        Err(_) => {
            return Err(FleetCredentialError::SignInAgain(RefreshUncertainty::Deadline).into());
        }
    };

    let grant = FleetAccessGrant::new(
        CachedFleetAccess {
            token: tokens.access.token.clone(),
            expires_at_seconds: tokens.access.expires_at_seconds,
        },
        key,
    );
    let replacement = encode_login(private_key, tokens)
        .map_err(|_| FleetCredentialError::SignInAgain(RefreshUncertainty::Save))?;
    save(KeychainStep::SaveSuccessor, marker, replacement)
        .await
        .map_err(|failure| match failure {
            // The successor may still be saved. The next flight waits for that and reads it,
            // so this caller must not be told that the login is gone.
            SaveFailure::TimedOut => FleetCredentialError::Save,
            SaveFailure::Refused(FleetCredentialError::Changed) => FleetCredentialError::Changed,
            SaveFailure::Refused(_) => FleetCredentialError::SignInAgain(RefreshUncertainty::Save),
        })?;
    Ok(grant)
}

enum SaveFailure {
    /// The save still runs and may yet replace the item.
    TimedOut,
    Refused(FleetCredentialError),
}

async fn save_while_locked(
    login: &FleetLogin,
    flight: &RefreshFlight,
    lock: &Arc<RefreshLockGuard>,
    step: KeychainStep,
    expected: Zeroizing<Vec<u8>>,
    replacement: Zeroizing<Vec<u8>>,
) -> Result<(), SaveFailure> {
    let store = login.store.clone();
    flight
        .run_keychain_step(step, lock, move || {
            store.compare_and_save(Some(&expected), &replacement)
        })
        .await
        .map_err(|failure| match failure {
            KeychainStepFailure::TimedOut => SaveFailure::TimedOut,
            KeychainStepFailure::NoAnswer => SaveFailure::Refused(FleetCredentialError::Save),
        })?
        .map_err(SaveFailure::Refused)
}
