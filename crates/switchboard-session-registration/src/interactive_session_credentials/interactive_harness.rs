//! The four harnesses whose directly opened chats can be admitted, and their spellings on
//! the CLI, the Router endpoint, Central's wire and `credentials.sqlite`.
use fleet_identity_protocol::HarnessKind;
use switchboard_credentials_store::StoredCredentialHarness;

/// The harnesses whose directly opened chats can be admitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum InteractiveHarness {
    Antigravity,
    Claude,
    Codex,
    Cursor,
}

/// A harness name that is not one of the four admissible harnesses.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("unknown harness {0:?}: use antigravity, claude, codex or cursor")]
pub struct UnknownInteractiveHarness(pub String);

impl InteractiveHarness {
    pub const ALL: [Self; 4] = [Self::Antigravity, Self::Claude, Self::Codex, Self::Cursor];

    pub fn parse(raw: &str) -> Result<Self, UnknownInteractiveHarness> {
        Self::ALL
            .into_iter()
            .find(|harness| harness.as_str() == raw)
            .ok_or_else(|| UnknownInteractiveHarness(raw.to_owned()))
    }

    /// The wire and CLI spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
        }
    }

    /// The Router endpoint the harness's sessions are addressed under.
    #[must_use]
    pub const fn endpoint_id(self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity-local",
            Self::Claude => "claude-local",
            Self::Codex => "codex-local",
            Self::Cursor => "cursor-local",
        }
    }

    /// The agent the Router itself starts for this harness, whose sessions a
    /// full-access create or elevation can name; Codex runs through the
    /// app-server, not as a Router-started provider.
    #[must_use]
    pub const fn provider_kind(self) -> Option<collaboration_protocol::ProviderKind> {
        match self {
            Self::Antigravity => Some(collaboration_protocol::ProviderKind::Antigravity),
            Self::Claude => Some(collaboration_protocol::ProviderKind::ClaudeCode),
            Self::Cursor => Some(collaboration_protocol::ProviderKind::Cursor),
            Self::Codex => None,
        }
    }

    pub(super) const fn harness_kind(self) -> HarnessKind {
        match self {
            Self::Antigravity => HarnessKind::Antigravity,
            Self::Claude => HarnessKind::Claude,
            Self::Codex => HarnessKind::Codex,
            Self::Cursor => HarnessKind::Cursor,
        }
    }

    pub(super) const fn stored(self) -> StoredCredentialHarness {
        match self {
            Self::Antigravity => StoredCredentialHarness::Antigravity,
            Self::Claude => StoredCredentialHarness::Claude,
            Self::Codex => StoredCredentialHarness::Codex,
            Self::Cursor => StoredCredentialHarness::Cursor,
        }
    }

    pub(crate) const fn from_stored(stored: StoredCredentialHarness) -> Option<Self> {
        Some(match stored {
            StoredCredentialHarness::Custom => return None,
            StoredCredentialHarness::Antigravity => Self::Antigravity,
            StoredCredentialHarness::Claude => Self::Claude,
            StoredCredentialHarness::Codex => Self::Codex,
            StoredCredentialHarness::Cursor => Self::Cursor,
        })
    }
}
