//! The debug-only custody seam: present under its feature, absent everywhere else.

use super::{HostConfig, HostConfigInputs, HostCoordinationPaths, HostDeadlines};
use std::{net::SocketAddr, path::Path};

fn host_config(root: &Path) -> HostConfig {
    HostConfig::new(HostConfigInputs {
        coordination_paths: HostCoordinationPaths::for_router_root(root),
        router_endpoint: SocketAddr::from(([127, 0, 0, 1], 45_001)),
        mcp_bind: SocketAddr::from(([127, 0, 0, 1], 45_002)),
        app_server_socket: root.join("app.sock"),
        managed_executable: root.join("codex"),
        deadlines: HostDeadlines::production(),
    })
}

/// Runs in the release test build, where the derived `Debug` lists every field that exists.
#[cfg(not(all(debug_assertions, feature = "runtime-test-support")))]
#[test]
fn a_release_host_has_no_custody_seam() {
    let text = format!("{:?}", host_config(Path::new("/tmp/preview-host-root")));
    assert!(text.contains("coordination_paths"));
    assert!(!text.contains("session_key_custody_fixture"));
    assert!(!text.contains("custody"));
}

#[cfg(all(debug_assertions, feature = "runtime-test-support"))]
mod with_the_seam {
    use super::*;
    use crate::HostSessionKeyCustodyFixture;
    use codex_router_secret_store::data_key_custody::{
        DataKeyCreation, DataKeyCustody as _, KeychainAccess, KeychainAccessError,
        KeychainDataKeyCustody,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[derive(Default)]
    struct CountingKeychain(AtomicUsize);

    impl KeychainAccess for CountingKeychain {
        fn read_secret(&self, _: &str, _: &str) -> Result<Option<Vec<u8>>, KeychainAccessError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(Some(vec![0x2a; 32]))
        }

        fn add_secret(&self, _: &str, _: &str, _: &[u8]) -> Result<(), KeychainAccessError> {
            Err(KeychainAccessError::Unavailable)
        }
    }

    #[tokio::test]
    async fn a_configured_host_reads_its_key_from_the_injected_keychain() {
        let root = tempfile::tempdir().unwrap();
        let keychain = Arc::new(CountingKeychain::default());
        let fixture = HostSessionKeyCustodyFixture::new(KeychainDataKeyCustody::with_keychain(
            root.path().join("custody"),
            keychain.clone(),
        ));
        assert_eq!(host_config(root.path()).session_key_custody_fixture(), None);

        let config = host_config(root.path()).with_session_key_custody_fixture(fixture.clone());

        // A restarted runtime clones the configuration, and must reach the same Keychain.
        let restarted = config.clone();
        assert_eq!(restarted, config);
        let custody = restarted.session_key_custody_fixture().unwrap().custody();
        custody.load(DataKeyCreation::MayCreate).await.unwrap();
        assert_eq!(keychain.0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_seam_does_not_print_where_the_key_lives() {
        let fixture = HostSessionKeyCustodyFixture::new(KeychainDataKeyCustody::production(
            "/private/place/of/the/key".into(),
        ));
        assert!(!format!("{fixture:?}").contains("place"));
    }
}
