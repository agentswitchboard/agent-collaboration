//! Values accepted at the operator and local Rex boundaries.
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RexInteractiveHarness {
    Antigravity,
    Claude,
    Codex,
    Cursor,
}

impl RexInteractiveHarness {
    /// Parse the harness spelling supplied by the local session admission command.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "antigravity" => Some(Self::Antigravity),
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "cursor" => Some(Self::Cursor),
            _ => None,
        }
    }

    pub(crate) fn is_shell(name: &str) -> bool {
        matches!(
            name,
            "sh" | "bash"
                | "zsh"
                | "fish"
                | "dash"
                | "ksh"
                | "csh"
                | "tcsh"
                | "nu"
                | "pwsh"
                | "login"
                | "su"
                | "sudo"
        )
    }

    pub fn accepts(self, name: &str, script: Option<&str>) -> bool {
        if Self::is_shell(name) {
            return false;
        }
        let interpreter = |needle: &str| {
            matches!(name, "node" | "bun")
                && script
                    .and_then(|s| Path::new(s).file_name())
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.contains(needle))
        };
        match self {
            Self::Antigravity => matches!(name, "agy" | "antigravity"),
            Self::Claude => name == "claude" || interpreter("claude"),
            Self::Codex => name == "codex" || interpreter("codex"),
            Self::Cursor => matches!(name, "agent" | "cursor") || interpreter("cursor"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RexServerUri {
    pub(crate) uri: String,
    pub(crate) path: PathBuf,
}
impl RexServerUri {
    pub fn parse(uri: &str) -> Option<Self> {
        let encoded = uri.strip_prefix("unix://")?;
        if !encoded.starts_with('/') || encoded.contains(['?', '#']) {
            return None;
        }
        let mut bytes = encoded.bytes();
        let mut path = Vec::new();
        while let Some(byte) = bytes.next() {
            path.push(if byte == b'%' {
                let mut digit = || char::from(bytes.next()?).to_digit(16);
                u8::try_from(digit()? * 16 + digit()?).ok()?
            } else {
                byte
            });
        }
        let path = String::from_utf8(path).ok()?;
        if path.contains('\0')
            || path.split('/').any(|part| matches!(part, "." | ".."))
            || !Path::new(&path).is_absolute()
        {
            return None;
        }
        Some(Self {
            uri: uri.into(),
            path: path.into(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RexBlockId(pub(crate) String);
impl RexBlockId {
    pub fn parse(block: &str) -> Option<Self> {
        let id = block.strip_prefix("block:")?;
        (Uuid::parse_str(id).ok()?.to_string() == id).then(|| Self(block.into()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RexSessionId(pub String);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RexInstanceId(pub Uuid);
#[derive(Clone, Debug)]
pub struct VerifiedRexTarget {
    pub(crate) server: RexServerUri,
    pub(crate) rex_block_id: RexBlockId,
}
impl VerifiedRexTarget {
    pub fn block(&self) -> &RexBlockId {
        &self.rex_block_id
    }
}
#[derive(Clone, Debug)]
pub struct VerifiedRexBinding {
    pub binding_id: Uuid,
    pub target: VerifiedRexTarget,
    pub harness: RexInteractiveHarness,
    pub rex_session_id: RexSessionId,
    pub rex_instance_id: RexInstanceId,
    pub harness_pid: i32,
    pub harness_started_at_ms: i64,
    pub owner_uid: u32,
    pub bound_at_ms: i64,
}

pub const REX_INBOX_NUDGE_TEXT: &str =
    ": Switchboard inbox updated - run agent-collaboration message inbox --json";
pub const REX_APPROVAL_NUDGE_TEXT: &str =
    ": Switchboard approval pending - run agent-collaboration approval list --json";
pub const REX_COMBINED_NUDGE_TEXT: &str = ": Switchboard inbox and approval pending - run agent-collaboration message inbox --json and agent-collaboration approval list --json";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RexNudgeKind {
    Inbox,
    Approval,
    Combined,
}
impl RexNudgeKind {
    pub fn text(self) -> &'static str {
        match self {
            Self::Inbox => REX_INBOX_NUDGE_TEXT,
            Self::Approval => REX_APPROVAL_NUDGE_TEXT,
            Self::Combined => REX_COMBINED_NUDGE_TEXT,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComposerState {
    Empty,
    NonEmpty,
    Unrecognized,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RexNudgeOutcome {
    Nudged,
    SkippedForegroundMismatch(RexSkipReason),
    SkippedCoalesced(RexCoalesced),
    Unavailable(RexUnavailableReason),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RexCoalesced {
    AlreadyNudged,
    CooldownActive,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RexSkipReason {
    PaneExited,
    HarnessExitedOrReused,
    ForegroundPidMismatch,
    ForegroundUidMismatch,
    ShellInForeground,
    HarnessNameMismatch,
    PasswordPrompt,
    CookedShellMode,
    KeyboardDisabled,
    BlockedOnUserPrompt,
    UnknownProgramStatus,
    FocusedByClient,
    ComposerNonEmpty,
    ComposerUnrecognized,
    QuietWindowPending,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RexUnavailableReason {
    FeatureDisabled,
    NoBinding,
    InvalidSocketPermissions,
    RexBinaryMissing,
    ServerUnreachable,
    ServerRestarted,
    BlockClosed,
    NonTerminalBlock,
    Timeout,
    ProtocolError,
    QueueFull,
    NotAdmitted,
    InvalidPeer,
}
impl From<RexUnavailableReason> for RexNudgeOutcome {
    fn from(reason: RexUnavailableReason) -> Self {
        Self::Unavailable(reason)
    }
}
impl From<RexSkipReason> for RexNudgeOutcome {
    fn from(reason: RexSkipReason) -> Self {
        Self::SkippedForegroundMismatch(reason)
    }
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RexFallbackConfig {
    pub enabled: bool,
    pub cooldown_secs: u64,
    pub skip_when_focused: bool,
    pub focused_quiet_window_secs: u64,
    pub rex_binary_path: Option<PathBuf>,
}
impl Default for RexFallbackConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            cooldown_secs: 60,
            skip_when_focused: false,
            focused_quiet_window_secs: 5,
            rex_binary_path: None,
        }
    }
}

#[cfg(test)]
#[path = "domain_test.rs"]
mod tests;
