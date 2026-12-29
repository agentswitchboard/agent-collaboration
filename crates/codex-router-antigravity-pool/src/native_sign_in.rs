//! Native enrollment passes only the digest and display hint to the account CLI.
use super::{EnrolledPrincipal, PROBE_LIMIT, PoolError};
use acp_provider_adapters::antigravity_profile_adapter::{
    AntigravityCliPort, NativeAntigravityCli,
};
use router_clock::RuntimeClock;
use std::{path::Path, process::Command};

pub struct NativeSignIn<'a> {
    cli: NativeAntigravityCli,
    clock: &'a dyn RuntimeClock,
}

impl<'a> NativeSignIn<'a> {
    pub fn new(clock: &'a dyn RuntimeClock) -> Self {
        Self {
            cli: NativeAntigravityCli {
                executable: "agy".into(),
            },
            clock,
        }
    }

    pub fn login(&self, home: &Path) -> Result<Command, PoolError> {
        self.login_with_mode(home, false)
    }

    pub fn login_with_mode(&self, home: &Path, no_browser: bool) -> Result<Command, PoolError> {
        self.cli
            .login_with_mode(home, no_browser)
            .map_err(|_| PoolError::Unavailable)
    }

    pub async fn status(&self, home: &Path) -> Result<Option<EnrolledPrincipal>, PoolError> {
        router_clock::timeout(self.clock, PROBE_LIMIT, self.cli.status(home))
            .await
            .map_err(|_| PoolError::Unavailable)?
            .map_err(|_| PoolError::Unavailable)?
            .map(|identity| EnrolledPrincipal::from_status(&identity))
            .transpose()
            .map_err(|_| PoolError::Unavailable)
    }
}
