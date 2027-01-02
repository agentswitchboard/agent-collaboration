//! A person's reusable, authenticated connection to Central.

pub mod approvals;
#[path = "person/automation.rs"]
pub mod automation;
pub mod bots;
pub mod collaborations;
mod connection_machine;
pub mod engine;
mod error;
mod fleet_target;
pub mod machines;
pub mod memberships;
#[path = "person/work_log.rs"]
pub mod work_log;
pub mod workspaces;

pub use error::{
    FleetCredentialError, FleetLoginError, FleetTargetError, MintErrorCode, OAuthTokenError,
    PersonLinkError, RefreshUncertainty, TokenExchangeError,
};
pub use fleet_target::FleetTarget;

mod device_login_answers;
mod device_login_machine;
mod dpop_proof;
mod fleet_access;
mod fleet_credential;
mod fleet_login;
pub use device_login_answers::DeviceLoginInstructions;
pub use fleet_login::DeviceLoginProgress;
mod gateway_upgrade;
pub use gateway_upgrade::GatewayUpgrade;
mod refresh_coordinator;
mod refresh_lock;
mod sign_in_body;
pub use fleet_credential::FleetCredentialStore;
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
