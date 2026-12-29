use super::*;
use codex_router_secret_store::data_key_custody::{KeychainAccess, KeychainAccessError};
use switchboard_machine_enrollment::{EnrollmentContext, SecretValue};

struct FixedKey;

impl KeychainAccess for FixedKey {
    fn read_secret(&self, _: &str, _: &str) -> Result<Option<Vec<u8>>, KeychainAccessError> {
        Ok(Some(vec![0x17; 32]))
    }

    fn add_secret(&self, _: &str, _: &str, _: &[u8]) -> Result<(), KeychainAccessError> {
        Err(KeychainAccessError::Unavailable)
    }
}

/// The credentials store refuses a root that others may read.
fn private_folder() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt as _;
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

async fn open_adapter(
    root: &std::path::Path,
    origin: &str,
) -> (LoopbackHttpsOriginAdapterStore, MachineId, SignInDeployment) {
    let clock: Arc<dyn RuntimeClock> = Arc::new(router_clock::SystemRuntimeClock::new());
    let machine_id = load_or_create_machine_id_with_clock(root, clock.as_ref(), 1)
        .await
        .unwrap();
    let custody = KeychainDataKeyCustody::with_keychain(root.join("custody"), Arc::new(FixedKey));
    let store = open_store(root, &custody, &machine_id, &clock)
        .await
        .unwrap();
    let _installed = switchboard_outbound_tls::install_post_quantum_tls_provider();
    let loopback = SignInClient::new_loopback_for_test(origin.parse().unwrap(), clock, |_| {})
        .unwrap()
        .deployment()
        .clone();
    let adapter = LoopbackHttpsOriginAdapterStore::new(store, loopback.clone()).unwrap();
    (adapter, machine_id, loopback)
}

fn binding(machine_id: MachineId, deployment: SignInDeployment) -> EnrollmentBinding {
    EnrollmentBinding {
        generation: BindingGeneration::from_persisted(1).unwrap(),
        context: EnrollmentContext {
            organization_id: "019f0000-0000-7000-8000-000000000001".parse().unwrap(),
            deployment,
            machine_id,
        },
        credential: RefreshCredential {
            enrollment_id: "019f0000-0000-7000-8000-000000000002".parse().unwrap(),
            refresh_token: SecretValue::new("first".to_owned()).unwrap(),
        },
        owner_person_id: None,
    }
}

#[tokio::test]
async fn the_binding_is_stored_as_https_and_read_back_as_loopback() {
    let folder = private_folder();
    let (adapter, machine_id, loopback) =
        open_adapter(folder.path(), "http://127.0.0.1:45003/").await;
    let binding = binding(machine_id, loopback);
    assert_eq!(
        adapter.replace(BindingGeneration::EMPTY, &binding).await,
        Ok(ConditionalWrite::Applied)
    );

    assert_eq!(adapter.read().await, Ok(StoredEnrollment::Active(binding)));
    let StoredEnrollment::Active(stored) = adapter.inner.read().await.unwrap() else {
        panic!("the enrollment was not stored");
    };
    assert_eq!(
        stored.context.deployment.origin().as_str(),
        "https://127.0.0.1:45003/"
    );
    adapter.inner.close().await.unwrap();
}

#[tokio::test]
async fn another_sign_ins_binding_is_refused_and_not_renamed() {
    let folder = private_folder();
    let (first, machine_id, loopback) =
        open_adapter(folder.path(), "http://127.0.0.1:45003/").await;
    let stored = binding(machine_id, loopback);
    first
        .replace(BindingGeneration::EMPTY, &stored)
        .await
        .unwrap();
    first.inner.close().await.unwrap();

    let (second, _, _) = open_adapter(folder.path(), "http://127.0.0.1:45009/").await;
    assert_eq!(
        second.read().await,
        Err(CredentialStoreError::EnrollmentScopeMismatch)
    );
    assert_eq!(
        second.replace(stored.generation, &stored).await,
        Err(CredentialStoreError::EnrollmentScopeMismatch)
    );
    second.inner.close().await.unwrap();
}
