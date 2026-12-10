//! Test doubles at the store's Keychain boundary, and an enrolled fixture store for journeys
//! that run a real message system against a fixture Central.
#![expect(
    clippy::expect_used,
    reason = "fixture setup stops the test at the first broken precondition"
)]
use std::{path::Path, sync::Arc};

pub use codex_router_secret_store::data_key_custody::{
    KeychainAccess, KeychainAccessError, KeychainDataKeyCustody,
};
use router_clock::RuntimeClock;
use switchboard_credentials_store::CREDENTIALS_DATABASE;
use switchboard_machine_enrollment::{
    BindingGeneration, ConditionalWrite, CredentialStore as _, EnrollmentBinding,
    EnrollmentContext, EnrollmentId, MachineId, OrganizationId, RefreshCredential, SecretValue,
    SignInDeployment,
};

use crate::MachineEnrollmentStore;

/// A Keychain whose data key is always present and that refuses to store a new one.
struct FixtureKeychain;

impl KeychainAccess for FixtureKeychain {
    fn read_secret(&self, _: &str, _: &str) -> Result<Option<Vec<u8>>, KeychainAccessError> {
        Ok(Some(vec![0x71; 32]))
    }

    fn add_secret(&self, _: &str, _: &str, _: &[u8]) -> Result<(), KeychainAccessError> {
        Err(KeychainAccessError::Unavailable)
    }
}

/// The machine's real store under `root`, with the fixture Keychain.
///
/// # Panics
/// When the store cannot open; a fixture has no other answer.
pub async fn open_fixture_store(
    root: &Path,
    machine_id: MachineId,
    clock: Arc<dyn RuntimeClock + Send + Sync>,
) -> MachineEnrollmentStore {
    MachineEnrollmentStore::open(
        &root.join(CREDENTIALS_DATABASE),
        KeychainDataKeyCustody::with_keychain(root.join("secrets"), Arc::new(FixtureKeychain)),
        machine_id,
        clock,
    )
    .await
    .expect("fixture enrollment store opens")
}

/// Writes the first enrollment binding into an empty store, as enrollment would, and answers
/// its context. The grant named no enrolling person.
///
/// # Panics
/// When the store already holds a binding or cannot write.
pub async fn write_fixture_enrollment(
    store: &MachineEnrollmentStore,
    machine_id: MachineId,
    organization_id: OrganizationId,
    enrollment_id: EnrollmentId,
) -> EnrollmentContext {
    write_fixture_enrollment_for_owner(store, machine_id, organization_id, enrollment_id, None)
        .await
}

/// [`write_fixture_enrollment`] for a grant whose access token named `owner_person_id` as
/// the enrolling person (`initiative/D135`).
///
/// # Panics
/// When the store already holds a binding or cannot write.
pub async fn write_fixture_enrollment_for_owner(
    store: &MachineEnrollmentStore,
    machine_id: MachineId,
    organization_id: OrganizationId,
    enrollment_id: EnrollmentId,
    owner_person_id: Option<switchboard_machine_enrollment::PersonId>,
) -> EnrollmentContext {
    let context = EnrollmentContext {
        machine_id,
        organization_id,
        deployment: SignInDeployment::new(
            "https://sign-in.example/"
                .parse()
                .expect("fixture sign-in URL"),
        )
        .expect("fixture sign-in deployment"),
    };
    assert_eq!(
        store
            .replace(
                BindingGeneration::EMPTY,
                &EnrollmentBinding {
                    context: context.clone(),
                    generation: BindingGeneration::from_persisted(1)
                        .expect("first binding generation"),
                    credential: RefreshCredential {
                        enrollment_id,
                        refresh_token: SecretValue::new("fixture-first-refresh".to_owned())
                            .expect("fixture refresh token"),
                    },
                    owner_person_id,
                }
            )
            .await
            .expect("fixture enrollment write"),
        ConditionalWrite::Applied
    );
    context
}
