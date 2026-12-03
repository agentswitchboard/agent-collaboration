use std::sync::{Arc, Mutex};

use super::*;
use crate::{
    data_key_custody::{
        DataKeyCreation, KeychainAccess, KeychainAccessError, KeychainDataKeyCustody,
        ROUTER_KEYCHAIN_SERVICE,
    },
    enrollment_row_sealer::{EnrollmentRowContext, EnrollmentRowCredential, EnrollmentRowSealer},
    test_support::MemoryDataKeyCustody,
};

const MACHINE_ID: &str = "019a0000-0000-7000-8000-000000000011";
const ENROLLMENT_ID: &str = "019a0000-0000-7000-8000-000000000033";
const CENTRAL_SESSION_ID: &str = "019a0000-0000-7000-8000-000000000044";
const OTHER_ID: &str = "019a0000-0000-7000-8000-000000000099";
const AGENT_SESSION_ID: &str = "agent-session-1";
const TEST_KEY: [u8; 32] = [0x54; 32];

fn context() -> SessionSecretContext {
    SessionSecretContext::new(
        MACHINE_ID,
        ENROLLMENT_ID,
        AGENT_SESSION_ID,
        CENTRAL_SESSION_ID,
    )
    .expect("canonical fixture context")
}

fn secret() -> SessionSecret {
    SessionSecret::copy_from("central-secret-æ").expect("nonempty fixture")
}

async fn fixture_sealer() -> SessionSecretSealer {
    SessionSecretSealer::load(&MemoryDataKeyCustody::holding(
        PooledCredentialDataKey::from_bytes(TEST_KEY),
    ))
    .await
    .expect("existing key")
}

#[tokio::test]
async fn a_sealed_secret_opens_only_for_its_own_session_row() {
    // Arrange
    let sealer = fixture_sealer().await;
    let sealed = sealer.seal(&context(), &secret()).expect("seal");
    let transplanted_rows = [
        (
            OTHER_ID,
            ENROLLMENT_ID,
            AGENT_SESSION_ID,
            CENTRAL_SESSION_ID,
        ),
        (MACHINE_ID, OTHER_ID, AGENT_SESSION_ID, CENTRAL_SESSION_ID),
        (
            MACHINE_ID,
            ENROLLMENT_ID,
            "agent-session-2",
            CENTRAL_SESSION_ID,
        ),
        (MACHINE_ID, ENROLLMENT_ID, AGENT_SESSION_ID, OTHER_ID),
    ];

    // Act and Assert: the row it was sealed for opens it.
    assert_eq!(
        sealer
            .open(&context(), &sealed)
            .expect("open")
            .expose_secret(),
        secret().expose_secret()
    );
    // Moved to row B by any one identity field, the ciphertext is refused.
    for (machine, enrollment, agent, central) in transplanted_rows {
        let row_b = SessionSecretContext::new(machine, enrollment, agent, central)
            .expect("canonical other row");
        assert!(matches!(
            sealer.open(&row_b, &sealed),
            Err(SecretStoreError::CredentialAuthenticationFailed)
        ));
    }
}

#[tokio::test]
async fn a_different_existing_key_cannot_open_the_session_envelope() {
    let original_sealer = fixture_sealer().await;
    let replacement_sealer = SessionSecretSealer::load(&MemoryDataKeyCustody::holding(
        PooledCredentialDataKey::from_bytes([0x32; 32]),
    ))
    .await
    .expect("different existing key");
    let context = context();
    let secret = secret();
    let sealed = original_sealer.seal(&context, &secret).expect("seal");

    assert!(matches!(
        replacement_sealer.open(&context, &sealed),
        Err(SecretStoreError::CredentialAuthenticationFailed)
    ));
    assert_eq!(
        original_sealer
            .open(&context, &sealed)
            .expect("original key")
            .expose_secret(),
        secret.expose_secret()
    );
}

#[tokio::test]
async fn a_same_length_ciphertext_change_fails_authentication() {
    let sealer = fixture_sealer().await;
    let context = context();
    let secret = secret();
    let sealed = sealer.seal(&context, &secret).expect("seal");
    let mut altered = sealed.clone();
    *altered.last_mut().expect("authentication tag") ^= 1;

    assert!(matches!(
        sealer.open(&context, &altered),
        Err(SecretStoreError::CredentialAuthenticationFailed)
    ));
    assert!(matches!(
        sealer.open(&context, &[]),
        Err(SecretStoreError::InvalidCredentialEnvelope)
    ));
    assert_eq!(
        sealer
            .open(&context, &sealed)
            .expect("intact envelope")
            .expose_secret(),
        secret.expose_secret()
    );
}

#[tokio::test]
async fn session_and_enrollment_rows_cannot_open_each_others_ciphertext() {
    // Arrange: both sealers share the one data key.
    let key = PooledCredentialDataKey::from_bytes(TEST_KEY);
    let sessions = SessionSecretSealer::load(&MemoryDataKeyCustody::holding(key.clone()))
        .await
        .expect("existing key");
    let enrollments = EnrollmentRowSealer::from_key(key);
    let enrollment_row = EnrollmentRowContext::new(
        MACHINE_ID,
        OTHER_ID,
        ENROLLMENT_ID,
        "https://signin.example/",
        1,
    )
    .expect("enrollment context");
    let session_blob = sessions.seal(&context(), &secret()).expect("seal session");
    let enrollment_blob = enrollments
        .seal(
            &enrollment_row,
            &EnrollmentRowCredential::copy_from("refresh-fixture").expect("token"),
        )
        .expect("seal enrollment");

    // Act and Assert
    assert!(matches!(
        enrollments.open(&enrollment_row, &session_blob),
        Err(SecretStoreError::CredentialAuthenticationFailed)
    ));
    assert!(matches!(
        sessions.open(&context(), &enrollment_blob),
        Err(SecretStoreError::CredentialAuthenticationFailed)
    ));
}

#[tokio::test]
async fn a_missing_key_is_key_missing_and_no_key_is_created() {
    // Arrange: the key existed, then went away, as a wiped Keychain.
    let custody = MemoryDataKeyCustody::default();
    custody
        .load(DataKeyCreation::MayCreate)
        .await
        .expect("first enrollment provisions the key");
    custody.remove_key();

    // Act
    let loaded = SessionSecretSealer::load(&custody).await;

    // Assert
    assert!(matches!(loaded, Err(SecretStoreError::KeyMissing)));
    assert!(!custody.holds_key());
    assert_eq!(
        custody.created_keys(),
        1,
        "only the first enrollment created one"
    );
}

#[derive(Default)]
struct KeychainItem {
    secret: Mutex<Option<(String, Vec<u8>)>>,
    adds: Mutex<usize>,
}

impl KeychainAccess for KeychainItem {
    fn read_secret(
        &self,
        service: &str,
        account: &str,
    ) -> Result<Option<Vec<u8>>, KeychainAccessError> {
        if service != ROUTER_KEYCHAIN_SERVICE {
            return Err(KeychainAccessError::ServiceRejected);
        }
        let item = self
            .secret
            .lock()
            .map_err(|_| KeychainAccessError::Unavailable)?;
        Ok(item
            .as_ref()
            .filter(|(stored, _)| stored == account)
            .map(|(_, secret)| secret.clone()))
    }

    fn add_secret(
        &self,
        service: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<(), KeychainAccessError> {
        if service != ROUTER_KEYCHAIN_SERVICE {
            return Err(KeychainAccessError::ServiceRejected);
        }
        *self
            .adds
            .lock()
            .map_err(|_| KeychainAccessError::Unavailable)? += 1;
        *self
            .secret
            .lock()
            .map_err(|_| KeychainAccessError::Unavailable)? =
            Some((account.to_owned(), secret.to_vec()));
        Ok(())
    }
}

#[tokio::test]
async fn a_removed_keychain_item_is_key_missing_and_the_keychain_gains_no_item() {
    // Arrange: an enrollment provisioned the Keychain item, which is then removed.
    let root = tempfile::TempDir::new().expect("temporary secret root");
    let keychain = Arc::new(KeychainItem::default());
    let custody =
        KeychainDataKeyCustody::with_keychain(root.path().to_path_buf(), keychain.clone());
    let enrollment_key = custody
        .load(DataKeyCreation::MayCreate)
        .await
        .expect("first enrollment provisions the key");
    let sealed = SessionSecretSealer(enrollment_key)
        .seal(&context(), &secret())
        .expect("seal under the original key");
    *keychain.secret.lock().expect("item") = None;

    // Act
    let loaded = SessionSecretSealer::load(&custody).await;

    // Assert: nothing was added to replace it, so the sealed secret stays unreadable.
    assert!(matches!(loaded, Err(SecretStoreError::KeyMissing)));
    assert_eq!(*keychain.adds.lock().expect("adds"), 1);
    assert!(keychain.secret.lock().expect("item").is_none());
    assert!(!sealed.is_empty());
}

#[test]
fn the_context_refuses_noncanonical_ids_and_an_empty_agent_session() {
    for (machine, enrollment, agent, central) in [
        ("", ENROLLMENT_ID, AGENT_SESSION_ID, CENTRAL_SESSION_ID),
        (
            MACHINE_ID,
            "not-a-uuid",
            AGENT_SESSION_ID,
            CENTRAL_SESSION_ID,
        ),
        (MACHINE_ID, ENROLLMENT_ID, "", CENTRAL_SESSION_ID),
        (
            MACHINE_ID,
            ENROLLMENT_ID,
            AGENT_SESSION_ID,
            "019A0000-0000-7000-8000-000000000044",
        ),
    ] {
        assert!(matches!(
            SessionSecretContext::new(machine, enrollment, agent, central),
            Err(SecretStoreError::InvalidSessionSecretContext)
        ));
    }
}

#[test]
fn the_associated_data_binds_the_domain_version_and_each_id() {
    let expected = b"switchboard.session-secret\x00\x01\
        \x00\x00\x00\x24019a0000-0000-7000-8000-000000000011\
        \x00\x00\x00\x24019a0000-0000-7000-8000-000000000033\
        \x00\x00\x00\x0fagent-session-1\
        \x00\x00\x00\x24019a0000-0000-7000-8000-000000000044";

    assert_eq!(context().associated_data().expect("encode"), expected);
}

#[test]
fn a_session_secret_rejects_empty_and_redacts_debug() {
    assert!(SessionSecret::copy_from("").is_none());
    assert_eq!(format!("{:?}", secret()), "[redacted]");
}
