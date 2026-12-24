//! Claude API keys have distinct authenticated context from setup tokens.
use crate::sealed_credential::ClaudeCredentialKind;

pub const API_KEY_KIND: &str = "api-key";
pub const API_KEY_SCHEMA_REVISION: u64 = 1;
pub(crate) const API_KEY: ClaudeCredentialKind = ClaudeCredentialKind {
    kind: API_KEY_KIND,
    revision: API_KEY_SCHEMA_REVISION,
};
