use crate::{
    BrokerRole,
    cdhash_manifest::{
        CdhashManifest, ML_DSA_65_PUBLIC_KEY_BYTES, ManifestDirAccess, TEAM,
        TUI_CDHASH_MANIFEST_FILE, TUI_CDHASH_MANIFEST_SIG_FILE,
    },
};
use std::{io, os::fd::AsFd};
use switchboard_local_peer_auth::{PeerPolicy, verify_connected_peer};
use tokio::net::UnixStream;

mod sealed {
    pub trait Sealed {}
}

pub trait LocalPeerAuthenticator: sealed::Sealed + Send + Sync {
    fn authenticate(&self, socket: &UnixStream) -> io::Result<BrokerRole>;
}

pub struct MacOsPeerAuthenticator(Profile);

enum Profile {
    Release(CdhashManifest),
    #[cfg(debug_assertions)]
    Debug,
    #[cfg(all(target_os = "macos", any(test, feature = "fixture-broker")))]
    SignedTest([u8; 20]),
}

impl MacOsPeerAuthenticator {
    pub fn for_release(manifest: CdhashManifest) -> Self {
        Self(Profile::Release(manifest))
    }

    #[cfg(debug_assertions)]
    pub fn for_debug() -> Self {
        Self(Profile::Debug)
    }

    #[cfg(all(target_os = "macos", any(test, feature = "fixture-broker")))]
    pub fn signed_test_peer(pin: [u8; 20]) -> Self {
        Self(Profile::SignedTest(pin))
    }

    fn matches(&self, socket: &UnixStream, binary: &str) -> bool {
        let id = format!("dev.shravansunder.{binary}");
        let (identifier, pin) = match &self.0 {
            Profile::Release(manifest) => {
                let Some(pin) = manifest.pin(&id) else {
                    return false;
                };
                (id, Some(pin))
            }
            #[cfg(debug_assertions)]
            Profile::Debug => (format!("{id}.debug"), None),
            #[cfg(all(target_os = "macos", any(test, feature = "fixture-broker")))]
            Profile::SignedTest(pin) => {
                ("dev.shravansunder.test.integration".to_owned(), Some(pin))
            }
        };
        verify_connected_peer(
            socket.as_fd(),
            &PeerPolicy {
                identifier: &identifier,
                team_id: TEAM,
                allowed_cdhashes: pin.map(std::slice::from_ref),
                require_hardened_runtime: true,
                require_empty_entitlements: true,
                allowed_entitlements: &[],
            },
        )
        .is_ok()
    }
}

impl sealed::Sealed for MacOsPeerAuthenticator {}
impl LocalPeerAuthenticator for MacOsPeerAuthenticator {
    fn authenticate(&self, socket: &UnixStream) -> io::Result<BrokerRole> {
        if self.matches(socket, "agentstudio-gateway") {
            Ok(BrokerRole::Gateway)
        } else if self.matches(socket, "agentstudio-daemon") {
            Ok(BrokerRole::Daemon)
        } else {
            Err(io::ErrorKind::PermissionDenied.into())
        }
    }
}

#[cfg(any(test, feature = "fixture-broker"))]
pub struct FixtureUidAuthenticator(pub BrokerRole);

#[cfg(any(test, feature = "fixture-broker"))]
impl sealed::Sealed for FixtureUidAuthenticator {}
#[cfg(any(test, feature = "fixture-broker"))]
impl LocalPeerAuthenticator for FixtureUidAuthenticator {
    fn authenticate(&self, socket: &UnixStream) -> io::Result<BrokerRole> {
        if socket.peer_cred()?.uid() == rustix::process::geteuid().as_raw() {
            Ok(self.0)
        } else {
            Err(io::ErrorKind::PermissionDenied.into())
        }
    }
}

/// Provisioned ML-DSA-65 verifying key for release TUI CDHash manifests (`keyId = f71d7ab80cb82f09`).
pub const RELEASE_TUI_MANIFEST_VERIFYING_KEY: Option<&'static [u8; ML_DSA_65_PUBLIC_KEY_BYTES]> =
    Some(&crate::release_verifying_key::RELEASE_TUI_MANIFEST_VERIFYING_KEY_BYTES);

#[derive(Debug, thiserror::Error)]
pub enum ReleaseTrustError {
    #[error("TUI manifest key not provisioned")]
    UnprovisionedKey,
    #[error("signed TUI manifest unavailable")]
    MissingManifest,
    #[error("TUI manifest verification failed")]
    InvalidManifest,
}

pub fn load_release_authenticator(
    manifest_dir: &std::path::Path,
    verifying_key: Option<&[u8; ML_DSA_65_PUBLIC_KEY_BYTES]>,
) -> Result<MacOsPeerAuthenticator, ReleaseTrustError> {
    let key = verifying_key.ok_or(ReleaseTrustError::UnprovisionedKey)?;
    // Hold one descriptor across both reads so a directory swap cannot redirect either file.
    let access = ManifestDirAccess::OwnerPrivate0700;
    let directory = access
        .open_directory(manifest_dir)
        .map_err(|_| ReleaseTrustError::MissingManifest)?;
    let read = |name: &str| {
        access
            .read_bounded_manifest_file(&directory, name)
            .map_err(|_| ReleaseTrustError::MissingManifest)
    };
    let manifest = CdhashManifest::verify(
        &read(TUI_CDHASH_MANIFEST_FILE)?,
        &read(TUI_CDHASH_MANIFEST_SIG_FILE)?,
        key,
        crate::cdhash_manifest::MIN_TUI_RELEASE_VERSION,
    )
    .map_err(|_| ReleaseTrustError::InvalidManifest)?;
    Ok(MacOsPeerAuthenticator::for_release(manifest))
}

#[cfg(test)]
#[path = "peer_authentication_test.rs"]
mod tests;
