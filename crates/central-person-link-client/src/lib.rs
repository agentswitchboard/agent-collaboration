//! A person's reusable, authenticated connection to Central.

pub mod approvals;
pub mod bots;
pub mod collaborations;
mod connection_machine;
mod error;
mod fleet_target;
pub mod machines;
pub mod memberships;
pub mod workspaces;

pub use error::{
    FleetCredentialError, FleetLoginError, FleetTargetError, PersonLinkError, RefreshUncertainty,
    TokenExchangeError,
};
pub use fleet_target::FleetTarget;

mod dpop_proof;
mod fleet_access;
mod fleet_credential;
mod fleet_login;
mod gateway_upgrade;
pub use gateway_upgrade::GatewayUpgrade;
mod refresh_lock;
pub use fleet_credential::{ExpectedCredential, FleetCredentialStore, LoadedCredential};
#[cfg(target_os = "macos")]
mod login_keychain;
#[cfg(target_os = "macos")]
pub use login_keychain::LoginKeychainCredential;

fn clock_uuid(millis: i64) -> uuid::Uuid {
    let millis = u64::try_from(millis).unwrap_or_default();
    let nanos = u32::try_from(millis % 1_000).unwrap_or_default() * 1_000_000;
    uuid::Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        millis / 1_000,
        nanos,
    ))
}

mod person_link_client;
mod person_socket;
pub use person_link_client::{
    PersonLinkClient, PersonTicketAuthoritySubscription, TicketAuthoritySubscriptionEnd,
};

#[cfg(feature = "test-support")]
pub mod test_support;
