use crate::BrokerRole;
use std::{io, os::fd::AsFd};
pub use switchboard_local_peer_auth::ReleaseVersion;
#[cfg(all(target_os = "macos", any(test, feature = "fixture-broker")))]
use switchboard_local_peer_auth::hardened_policy;
use switchboard_local_peer_auth::{
    OwnProgram, PeerPolicy, SWITCHBOARD_TEAM_ID, verify_connected_peer,
};
use tokio::net::UnixStream;

/// Apple Developer ID team that signs every broker peer.
pub const TEAM: &str = SWITCHBOARD_TEAM_ID;
/// Oldest sealed `CFBundleShortVersionString` a release gateway may carry.
pub const MIN_GATEWAY_VERSION: ReleaseVersion = ReleaseVersion::new(0, 1, 0);
/// Oldest sealed `CFBundleShortVersionString` a release daemon may carry. The
/// daemon upgrades independently of the gateway, so it has its own floor.
pub const MIN_DAEMON_VERSION: ReleaseVersion = ReleaseVersion::new(0, 1, 0);

mod sealed {
    pub trait Sealed {}
}

pub trait LocalPeerAuthenticator: sealed::Sealed + Send + Sync {
    fn authenticate(&self, socket: &UnixStream) -> io::Result<BrokerRole>;
}

/// The two signed executables that may connect to the broker's sockets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PeerBinary {
    Gateway,
    Daemon,
}

impl PeerBinary {
    /// Checked in this order; the first matching signature decides the role.
    const ALL: [Self; 2] = [Self::Gateway, Self::Daemon];

    const fn own_program(self) -> OwnProgram {
        match self {
            Self::Gateway => OwnProgram::Gateway,
            Self::Daemon => OwnProgram::Daemon,
        }
    }

    fn role(self) -> BrokerRole {
        match self {
            Self::Gateway => BrokerRole::Gateway,
            Self::Daemon => BrokerRole::Daemon,
        }
    }

    fn min_release_version(self) -> ReleaseVersion {
        match self {
            Self::Gateway => MIN_GATEWAY_VERSION,
            Self::Daemon => MIN_DAEMON_VERSION,
        }
    }
}

/// Release peers are not pinned to a CDHash; each must seal at least its own
/// minimum version in its signed `Info.plist`.
pub(crate) fn release_policy_for(peer: PeerBinary) -> PeerPolicy<'static> {
    peer.own_program()
        .release_policy(Some(peer.min_release_version()))
}

pub struct MacOsPeerAuthenticator(Profile);

enum Profile {
    Release,
    #[cfg(debug_assertions)]
    Debug,
    #[cfg(all(target_os = "macos", any(test, feature = "fixture-broker")))]
    SignedTest([u8; 20]),
}

impl MacOsPeerAuthenticator {
    pub fn for_release() -> Self {
        Self(Profile::Release)
    }

    #[cfg(debug_assertions)]
    pub fn for_debug() -> Self {
        Self(Profile::Debug)
    }

    #[cfg(all(target_os = "macos", any(test, feature = "fixture-broker")))]
    pub fn signed_test_peer(pin: [u8; 20]) -> Self {
        Self(Profile::SignedTest(pin))
    }

    fn policy_for(&self, peer: PeerBinary) -> PeerPolicy<'_> {
        match &self.0 {
            Profile::Release => release_policy_for(peer),
            #[cfg(debug_assertions)]
            Profile::Debug => peer.own_program().debug_policy(),
            #[cfg(all(target_os = "macos", any(test, feature = "fixture-broker")))]
            Profile::SignedTest(pin) => hardened_policy(
                "dev.shravansunder.test.integration",
                Some(std::slice::from_ref(pin)),
                None,
            ),
        }
    }
}

impl sealed::Sealed for MacOsPeerAuthenticator {}
impl LocalPeerAuthenticator for MacOsPeerAuthenticator {
    fn authenticate(&self, socket: &UnixStream) -> io::Result<BrokerRole> {
        PeerBinary::ALL
            .into_iter()
            .find(|&peer| verify_connected_peer(socket.as_fd(), &self.policy_for(peer)).is_ok())
            .map(PeerBinary::role)
            .ok_or_else(|| io::ErrorKind::PermissionDenied.into())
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

#[cfg(test)]
#[path = "peer_authentication_test.rs"]
mod tests;
