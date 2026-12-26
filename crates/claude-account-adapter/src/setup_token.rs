//! Sealed credentials created by Claude's setup-token flow.
use crate::sealed_credential::ClaudeCredentialKind;

pub const SETUP_TOKEN_KIND: &str = "setup-token";
pub const SETUP_TOKEN_SCHEMA_REVISION: u64 = 1;
pub(crate) const SETUP_TOKEN: ClaudeCredentialKind = ClaudeCredentialKind {
    kind: SETUP_TOKEN_KIND,
    revision: SETUP_TOKEN_SCHEMA_REVISION,
};

#[cfg(test)]
#[path = "setup_token_test.rs"]
mod tests;
