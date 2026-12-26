//! Which Portal a token may go to. Sign-in names the address with each token; the first one of
//! this Router run holds for all that follow.

use std::sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
};
use url::{Origin, Url};
use workspace_ids::WorkspaceId;

#[derive(Default)]
pub(crate) struct PortalAddress {
    origin: OnceLock<Origin>,
    change_reported: AtomicBool,
}

/// The address is not one this Router sends a token to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PortalAddressRefused;

impl PortalAddress {
    pub(crate) fn accept(
        &self,
        named: Url,
        workspace: &WorkspaceId,
    ) -> Result<Url, PortalAddressRefused> {
        let well_formed = named.scheme() == "https"
            && named.has_host()
            && named.username().is_empty()
            && named.password().is_none()
            && named.query().is_none()
            && named.fragment().is_none()
            && named.path() == format!("/workspaces/{}/mcp", workspace.as_str());
        if !well_formed || self.origin.get_or_init(|| named.origin()) != &named.origin() {
            if !self.change_reported.swap(true, Ordering::Relaxed) {
                tracing::error!(
                    "sign-in named a Portal address this Router does not accept; no connector token is sent there"
                );
            }
            return Err(PortalAddressRefused);
        }
        Ok(named)
    }
}

#[cfg(test)]
#[path = "portal_address_test.rs"]
mod tests;
