//! Reuses the saved access token, or spends the saved single-use refresh token
//! for a new one while holding the item's cross-process refresh lock.

use std::sync::Arc;

use reqwest::Client;
use router_clock::{ClockInstant, RuntimeClock, timeout_at};
use zeroize::Zeroizing;

use crate::{
    FleetCredentialError, FleetCredentialStore, FleetTarget, LoadedCredential, PersonLinkError,
    RefreshUncertainty, TokenExchangeError, clock_uuid,
    dpop_proof::{DpopKey, ProofRequest},
    fleet_credential::{
        CachedFleetAccess, FleetAccessGrant, OwnedExpectedCredential, StoredFleetCredential,
        TokenGrant, decode_item, encode_item, exchange_token, load_item, save_item, save_login,
    },
    refresh_lock::acquire_refresh_lock,
};

/// A saved access token is reused only while more than this many seconds remain.
pub(crate) const ACCESS_REUSE_MARGIN_SECONDS: i64 = 60;

/// What the caller can accept from the saved access token.
#[derive(Clone, Copy)]
pub(crate) enum AccessDemand<'rejected> {
    /// Any saved access token outside the reuse margin.
    Usable,
    /// Sign-in refused this access token; only a different one will do.
    ReplacingRejected(&'rejected str),
}

impl AccessDemand<'_> {
    fn accepts(self, access: &CachedFleetAccess, clock: &dyn RuntimeClock) -> bool {
        let now_seconds = clock.now().unix_millis().div_euclid(1000);
        let outside_margin =
            now_seconds.saturating_add(ACCESS_REUSE_MARGIN_SECONDS) < access.expires_at_seconds;
        outside_margin
            && match self {
                Self::Usable => true,
                Self::ReplacingRejected(rejected) => access.token.as_str() != rejected,
            }
    }
}

pub(crate) async fn fleet_access(
    http: &Client,
    target: &FleetTarget,
    store: Arc<dyn FleetCredentialStore>,
    clock: &dyn RuntimeClock,
    deadline: ClockInstant,
    demand: AccessDemand<'_>,
) -> Result<FleetAccessGrant, PersonLinkError> {
    if let Some(grant) = saved_access(store.clone(), clock, demand).await? {
        return Ok(grant);
    }
    // Another process may hold the lock mid-refresh with its marker saved. Waiting
    // here and reading again lets this process use that refresh's successor.
    let _refreshing = acquire_refresh_lock(store.refresh_lock_path(), clock, deadline).await?;
    let loaded = load_item(store.clone())
        .await?
        .ok_or(FleetCredentialError::Missing)?;
    let StoredFleetCredential::Ready {
        ml_dsa_65_seed,
        refresh_token,
        access,
    } = decode_item(&loaded.bytes)?
    else {
        // Nobody holds the lock, so this marker is a refresh that may have spent the token.
        return Err(FleetCredentialError::SignInAgain(RefreshUncertainty::NoSavedSuccessor).into());
    };
    let key = DpopKey::import(&ml_dsa_65_seed)?;
    if demand.accepts(&access, clock) {
        return Ok(FleetAccessGrant::new(access, key));
    }
    refresh_while_locked(
        http,
        target,
        store,
        clock,
        deadline,
        SavedLogin {
            loaded,
            ml_dsa_65_seed,
            refresh_token,
            key,
        },
    )
    .await
}

/// The lock-free read: a saved access token the caller accepts, or `None` to refresh.
async fn saved_access(
    store: Arc<dyn FleetCredentialStore>,
    clock: &dyn RuntimeClock,
    demand: AccessDemand<'_>,
) -> Result<Option<FleetAccessGrant>, PersonLinkError> {
    let Some(loaded) = load_item(store).await? else {
        return Ok(None);
    };
    match decode_item(&loaded.bytes) {
        Ok(StoredFleetCredential::Ready {
            ml_dsa_65_seed,
            access,
            ..
        }) if demand.accepts(&access, clock) => Ok(Some(FleetAccessGrant::new(
            access,
            DpopKey::import(&ml_dsa_65_seed)?,
        ))),
        _ => Ok(None),
    }
}

struct SavedLogin {
    loaded: LoadedCredential,
    ml_dsa_65_seed: Zeroizing<String>,
    refresh_token: Zeroizing<String>,
    key: DpopKey,
}

async fn refresh_while_locked(
    http: &Client,
    target: &FleetTarget,
    store: Arc<dyn FleetCredentialStore>,
    clock: &dyn RuntimeClock,
    deadline: ClockInstant,
    saved: SavedLogin,
) -> Result<FleetAccessGrant, PersonLinkError> {
    let SavedLogin {
        loaded,
        ml_dsa_65_seed,
        refresh_token,
        key,
    } = saved;
    let proof = key.proof(ProofRequest::TokenEndpoint, &target.token_url(), clock)?;
    let thumbprint = key.thumbprint()?;
    if clock.monotonic_now() >= deadline {
        return Err(PersonLinkError::Deadline);
    }

    // Only the process that installs this marker may send the predecessor or save its successor.
    let marker = encode_item(&StoredFleetCredential::LoginRequired {
        refresh_attempt: clock_uuid(clock.now().unix_millis()),
    })?;
    let saved_marker = save_item(
        store.clone(),
        OwnedExpectedCredential::Observed(loaded.clone()),
        marker,
    )
    .await?;

    let exchanged = timeout_at(
        clock,
        deadline,
        exchange_token(
            http,
            target,
            TokenGrant::Refresh(&refresh_token),
            proof,
            &thumbprint,
        ),
    )
    .await;
    let tokens = match exchanged {
        Ok(Ok(tokens)) => tokens,
        Ok(Err(TokenExchangeError::Unreached)) => {
            // No request byte left this process, so the predecessor is still unspent.
            save_item(
                store,
                OwnedExpectedCredential::Observed(saved_marker),
                loaded.bytes,
            )
            .await
            .map_err(|_| FleetCredentialError::SignInAgain(RefreshUncertainty::Save))?;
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
    save_login(
        store,
        OwnedExpectedCredential::Observed(saved_marker),
        ml_dsa_65_seed,
        tokens,
    )
    .await
    .map_err(|error| match error {
        FleetCredentialError::Changed => error,
        _ => FleetCredentialError::SignInAgain(RefreshUncertainty::Save),
    })?;
    Ok(grant)
}
