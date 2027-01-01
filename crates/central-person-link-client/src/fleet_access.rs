//! Reuses the saved access token, or sends the saved refresh token for a new one while
//! holding the item's cross-process refresh lock.
//!
//! The refresh runs as the coordinator's detached flight. A caller that times out or
//! goes away leaves it running, so the successor Sign-in issued still gets saved.

use std::sync::Arc;

use reqwest::Client;
use router_clock::{ClockInstant, RuntimeClock, timeout_at};
use zeroize::Zeroizing;

use crate::{
    FleetCredentialError, FleetCredentialStore, FleetTarget, PersonLinkError, RefreshUncertainty,
    clock_uuid,
    dpop_proof::{DpopKey, ProofRequest},
    fleet_credential::{
        AccessDemand, CachedFleetAccess, FleetAccessGrant, StoredFleetCredential, decode_item,
        encode_item, encode_login, exchange_token,
    },
    refresh_coordinator::{
        FlightAdmission, FlightOutcome, KeychainAction, KeychainStep, KeychainStepFailure,
        RefreshCoordinator, RefreshFailure, RefreshFlight, log_successor_saved,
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

/// `deadline` bounds this caller's wait, also for its own Keychain load. The refresh itself runs
/// on the coordinator's budget.
pub(crate) async fn fleet_access(
    login: &FleetLogin,
    coordinator: &RefreshCoordinator,
    deadline: ClockInstant,
    demand: AccessDemand,
) -> Result<Arc<FleetAccessGrant>, PersonLinkError> {
    let clock = login.clock.as_ref();
    let in_time = || {
        if clock.monotonic_now() >= deadline {
            return Err(PersonLinkError::Deadline);
        }
        Ok(())
    };
    loop {
        in_time()?;
        if let Some(grant) = saved_access(login, coordinator, deadline, &demand).await? {
            return Ok(Arc::new(grant));
        }
        in_time()?;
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
    login: &FleetLogin,
    coordinator: &RefreshCoordinator,
    deadline: ClockInstant,
    demand: &AccessDemand,
) -> Result<Option<FleetAccessGrant>, PersonLinkError> {
    let clock = login.clock.as_ref();
    let store = login.store.clone();
    let loaded = coordinator
        .load_without_lock(clock, deadline, move || store.load())
        .await
        .map_err(load_failure)?;
    match loaded.as_deref().map(|item| decode_item(item)) {
        Some(Ok(StoredFleetCredential::Ready {
            private_key,
            access,
            ..
        })) if demand.accepts(&access, clock) => Ok(Some(FleetAccessGrant::new(
            access,
            import_key(&private_key)?,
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
    // Another process may hold the lock mid-refresh. Waiting here and reading again lets
    // this process use that refresh's successor.
    let locked = acquire_refresh_lock(
        login.store.refresh_lock_path(),
        flight.clock(),
        flight.deadline(),
    )
    .await;
    let lock = Arc::new(locked.inspect_err(|error| {
        RefreshFailure {
            step: "acquire_refresh_lock",
            failure_kind: match error {
                PersonLinkError::Deadline => "lock_timeout",
                other => other.failure_kind(),
            },
            http_status: None,
            keychain_action: KeychainAction::Unchanged,
        }
        .log();
    })?);
    let loaded = load_while_locked(&login, &flight, &lock)
        .await
        .map_err(load_failure)?
        .ok_or_else(|| not_loaded(FleetCredentialError::Missing))?;
    let StoredFleetCredential::Ready {
        private_key,
        refresh_token,
        access,
    } = decode_item(&loaded).map_err(not_loaded)?
    else {
        return Err(not_loaded(FleetCredentialError::SignInAgain(
            RefreshUncertainty::NoSavedSuccessor,
        ))
        .into());
    };
    let key = import_key(&private_key)?;
    if demand.accepts(&access, flight.clock()) {
        return Ok(Arc::new(FleetAccessGrant::new(access, key)));
    }
    refresh_while_locked(
        &login,
        &flight,
        &lock,
        &demand,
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

/// Sends the saved refresh token and leaves the item alone until Sign-in has answered.
///
/// Sign-in accepts that token again until its successor is used, so after a lost answer or
/// a failed save the next refresh continues with the item as it is.
async fn refresh_while_locked(
    login: &FleetLogin,
    flight: &RefreshFlight,
    lock: &Arc<RefreshLockGuard>,
    demand: &AccessDemand,
    saved: SavedLogin,
) -> Result<FleetAccessGrant, PersonLinkError> {
    let SavedLogin {
        loaded,
        private_key,
        refresh_token,
        key,
    } = saved;
    let (clock, deadline) = (flight.clock(), flight.deadline());
    let proof = key
        .proof(
            ProofRequest::TokenEndpoint,
            &login.target.token_url(),
            clock,
        )
        .map_err(not_signed)?;
    let thumbprint = key.thumbprint().map_err(not_signed)?;
    let not_exchanged = |failure_kind, http_status| {
        RefreshFailure {
            step: "token_exchange",
            failure_kind,
            http_status,
            keychain_action: KeychainAction::Preserved,
        }
        .log();
    };
    if clock.monotonic_now() >= deadline {
        not_exchanged("deadline", None);
        return Err(PersonLinkError::Deadline);
    }

    let exchange = exchange_token(
        &login.http,
        &login.target,
        &refresh_token,
        proof,
        &thumbprint,
    );
    let Ok(exchanged) = timeout_at(clock, deadline, exchange).await else {
        not_exchanged("deadline", None);
        return Err(PersonLinkError::Deadline);
    };
    let tokens = match exchanged {
        Ok(tokens) => tokens,
        Err(error) => {
            not_exchanged(error.failure_kind(), error.http_status());
            if error.is_definite_grant_refusal() {
                return retire_refused_login(login, flight, lock, demand, loaded).await;
            }
            return Err(FleetCredentialError::Exchange(error).into());
        }
    };

    let grant = FleetAccessGrant::new(
        CachedFleetAccess {
            token: tokens.access.token.clone(),
            expires_at_seconds: tokens.access.expires_at_seconds,
        },
        key,
    );
    let successor = encode_login(private_key, tokens).inspect_err(|_| not_encoded())?;
    let step = KeychainStep::SaveSuccessor;
    match save_while_locked(login, flight, lock, step, loaded, successor).await {
        Ok(()) => {
            log_successor_saved();
            Ok(grant)
        }
        Err(KeychainStepFailure::Refused(error @ FleetCredentialError::Changed)) => {
            not_saved(step, error.failure_kind(), KeychainAction::PreservedChanged);
            Err(error.into())
        }
        Err(KeychainStepFailure::Refused(_)) => {
            not_saved(
                step,
                FleetCredentialError::Save.failure_kind(),
                KeychainAction::Preserved,
            );
            Err(FleetCredentialError::Save.into())
        }
        // The successor may still be saved. The next flight waits for that and reads it.
        Err(KeychainStepFailure::TimedOut) => Err(FleetCredentialError::Save.into()),
    }
}

/// Sign-in refused the grant for good. Marks the item so nobody sends its token again, unless
/// a new login replaced it meanwhile: that login stays, and serves this caller if it can.
async fn retire_refused_login(
    login: &FleetLogin,
    flight: &RefreshFlight,
    lock: &Arc<RefreshLockGuard>,
    demand: &AccessDemand,
    refused: Zeroizing<Vec<u8>>,
) -> Result<FleetAccessGrant, PersonLinkError> {
    let refusal = FleetCredentialError::GrantRefused;
    let marker = encode_item(&StoredFleetCredential::LoginRequired {
        refresh_attempt: clock_uuid(flight.clock().now().unix_millis()),
    })
    .map_err(|_| {
        not_encoded();
        refusal
    })?;
    let step = KeychainStep::MarkLoginRequired;
    match save_while_locked(login, flight, lock, step, refused, marker).await {
        Ok(()) => {
            RefreshFailure {
                step: step.as_str(),
                failure_kind: refusal.failure_kind(),
                http_status: refusal.http_status(),
                keychain_action: KeychainAction::MarkedLoginRequired,
            }
            .log();
            Err(refusal.into())
        }
        Err(KeychainStepFailure::Refused(changed @ FleetCredentialError::Changed)) => {
            let newer = read_newer_login(login, flight, lock).await;
            let kept = match newer {
                Some(_) => KeychainAction::PreservedNewerLogin,
                None => KeychainAction::PreservedChanged,
            };
            not_saved(step, changed.failure_kind(), kept);
            match newer {
                Some((access, key)) if demand.accepts(&access, flight.clock()) => {
                    Ok(FleetAccessGrant::new(access, key))
                }
                Some(_) | None => Err(changed.into()),
            }
        }
        Err(KeychainStepFailure::Refused(_)) => {
            not_saved(
                step,
                FleetCredentialError::Save.failure_kind(),
                KeychainAction::Failed,
            );
            Err(refusal.into())
        }
        Err(KeychainStepFailure::TimedOut) => Err(FleetCredentialError::Save.into()),
    }
}

/// The login another program saved during this refresh. `None`, with the reason logged, when
/// the item cannot be read or used; `None` alone when it is gone or marked as ended.
async fn read_newer_login(
    login: &FleetLogin,
    flight: &RefreshFlight,
    lock: &Arc<RefreshLockGuard>,
) -> Option<(CachedFleetAccess, DpopKey)> {
    let item = match load_while_locked(login, flight, lock).await {
        Ok(item) => item?,
        Err(KeychainStepFailure::Refused(error)) => {
            not_loaded(error);
            return None;
        }
        // The flight logged this when it gave up on the call.
        Err(KeychainStepFailure::TimedOut) => return None,
    };
    match decode_item(&item).map_err(not_loaded).ok()? {
        StoredFleetCredential::Ready {
            private_key,
            access,
            ..
        } => {
            let key = DpopKey::import(&private_key).map_err(not_loaded).ok()?;
            Some((access, key))
        }
        StoredFleetCredential::LoginRequired { .. } => None,
    }
}

async fn load_while_locked(
    login: &FleetLogin,
    flight: &RefreshFlight,
    lock: &Arc<RefreshLockGuard>,
) -> Result<Option<Zeroizing<Vec<u8>>>, KeychainStepFailure> {
    let store = login.store.clone();
    flight
        .run_keychain_step(KeychainStep::LoadCredential, lock, move || store.load())
        .await
}

async fn save_while_locked(
    login: &FleetLogin,
    flight: &RefreshFlight,
    lock: &Arc<RefreshLockGuard>,
    step: KeychainStep,
    expected: Zeroizing<Vec<u8>>,
    replacement: Zeroizing<Vec<u8>>,
) -> Result<(), KeychainStepFailure> {
    let store = login.store.clone();
    flight
        .run_keychain_step(step, lock, move || {
            store.compare_and_save(Some(&expected), &replacement)
        })
        .await
}

fn import_key(private_key: &str) -> Result<DpopKey, FleetCredentialError> {
    DpopKey::import(private_key).inspect_err(|_| {
        RefreshFailure {
            step: "sign_dpop_proof",
            failure_kind: "invalid_private_key",
            http_status: None,
            keychain_action: KeychainAction::Preserved,
        }
        .log();
    })
}

/// The coordinator already logged a load that ran out of time.
fn load_failure(failure: KeychainStepFailure) -> PersonLinkError {
    match failure {
        KeychainStepFailure::TimedOut => PersonLinkError::Deadline,
        KeychainStepFailure::Refused(error) => not_loaded(error).into(),
    }
}

/// Logs why the saved item cannot be used, and returns that reason.
fn not_loaded(error: FleetCredentialError) -> FleetCredentialError {
    RefreshFailure {
        step: KeychainStep::LoadCredential.as_str(),
        failure_kind: error.failure_kind(),
        http_status: None,
        keychain_action: KeychainAction::Unchanged,
    }
    .log();
    error
}

fn not_signed(error: FleetCredentialError) -> FleetCredentialError {
    RefreshFailure {
        step: "sign_dpop_proof",
        failure_kind: error.failure_kind(),
        http_status: None,
        keychain_action: KeychainAction::Preserved,
    }
    .log();
    error
}

fn not_encoded() {
    RefreshFailure {
        step: "encode_credential",
        failure_kind: "encode_error",
        http_status: None,
        keychain_action: KeychainAction::Preserved,
    }
    .log();
}

fn not_saved(step: KeychainStep, failure_kind: &'static str, keychain_action: KeychainAction) {
    RefreshFailure {
        step: step.as_str(),
        failure_kind,
        http_status: None,
        keychain_action,
    }
    .log();
}
