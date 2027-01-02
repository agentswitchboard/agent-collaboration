//! Values accepted at the operator and local Rex boundaries.
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Executable identity observed by Rex or the operating system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Foreground {
    pub pid: i32,
    pub user_id: u32,
    /// File name of the running executable.
    pub name: String,
    /// The running executable with its links resolved.
    pub path: Option<String>,
    /// The script an interpreter runs.
    pub script: Option<String>,
}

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

    /// Whether this program is what really runs in the pane, told by the running file. The name a
    /// process gives itself (`argv0`) is never asked. Three of the programs keep running from a
    /// file that is not named after them, or no longer:
    ///
    /// - Claude and Cursor keep each version under `<product>/versions/`, so the file is called
    ///   `2.1.358` or `node`. Cursor hides an old version (`versions/.<v>`) while it may still
    ///   run, and its script is then not found any more.
    /// - Antigravity renames its running file when it updates itself.
    pub fn accepts(self, foreground: &Foreground) -> bool {
        let name = foreground.name.as_str();
        if Self::is_shell(name) {
            return false;
        }
        let script = foreground.script.as_deref().map(Path::new);
        let interpreter = |needle: &str| {
            matches!(name, "node" | "bun")
                && script
                    .and_then(Path::file_name)
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.contains(needle))
        };
        let folder = foreground
            .path
            .as_deref()
            .map(Path::new)
            .and_then(Path::parent);
        match self {
            Self::Antigravity => {
                matches!(name, "agy" | "antigravity") || is_replaced_antigravity(name)
            }
            Self::Claude => {
                name == "claude"
                    || interpreter("claude")
                    || folder.is_some_and(|folder| holds_versions_of(folder, "claude"))
            }
            Self::Codex => name == "codex" || interpreter("codex"),
            Self::Cursor => {
                matches!(name, "agent" | "cursor")
                    || interpreter("cursor")
                    || (name == "node"
                        && folder.is_some_and(|version| runs_cursor_version(version, script)))
            }
        }
    }
}

fn holds_versions_of(folder: &Path, product: &str) -> bool {
    folder.ends_with(Path::new(product).join("versions"))
}
/// `agy.<digits>.old`, the name that Antigravity gives its running file when it updates itself.
fn is_replaced_antigravity(name: &str) -> bool {
    name.strip_prefix("agy.")
        .and_then(|name| name.strip_suffix(".old"))
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
}
fn runs_cursor_version(version: &Path, script: Option<&Path>) -> bool {
    let hidden = version
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with('.'));
    version
        .parent()
        .is_some_and(|versions| holds_versions_of(versions, "cursor-agent"))
        && match script {
            Some(script) => script == version.join("index.js"),
            None => hidden,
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
#[derive(Clone, Debug, PartialEq, Eq)]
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
    /// The running file's name when the chat was bound.
    pub program_name: String,
    pub owner_uid: u32,
    pub bound_at_ms: i64,
}

impl VerifiedRexBinding {
    /// Whether the bound program is still in front. The caller has compared the process and its
    /// start, so this only rules out that the process became another program meanwhile. When the
    /// running file was deleted, Rex knows no path and gives the name the system started it by.
    pub(crate) fn still_runs(&self, foreground: &Foreground) -> bool {
        self.harness.accepts(foreground)
            || (foreground.path.is_none()
                && !RexInteractiveHarness::is_shell(&foreground.name)
                && foreground.name == self.program_name)
    }
}

/// A binding as the store keeps it: plain values, believed only after they parse again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedRexPane {
    pub binding_id: Uuid,
    pub harness: RexInteractiveHarness,
    pub server: String,
    pub block: String,
    pub rex_session_id: String,
    pub rex_instance_id: Uuid,
    pub harness_pid: i32,
    pub harness_started_at_ms: i64,
    pub program_name: String,
    pub bound_at_ms: i64,
}
impl From<&VerifiedRexBinding> for SavedRexPane {
    fn from(binding: &VerifiedRexBinding) -> Self {
        Self {
            binding_id: binding.binding_id,
            harness: binding.harness,
            server: binding.target.server.uri.clone(),
            block: binding.target.rex_block_id.0.clone(),
            rex_session_id: binding.rex_session_id.0.clone(),
            rex_instance_id: binding.rex_instance_id.0,
            harness_pid: binding.harness_pid,
            harness_started_at_ms: binding.harness_started_at_ms,
            program_name: binding.program_name.clone(),
            bound_at_ms: binding.bound_at_ms,
        }
    }
}
impl SavedRexPane {
    pub(crate) fn into_binding(self, owner_uid: u32) -> Option<VerifiedRexBinding> {
        if self.harness_pid <= 1 || self.rex_session_id.is_empty() || self.program_name.is_empty() {
            return None;
        }
        Some(VerifiedRexBinding {
            binding_id: self.binding_id,
            target: VerifiedRexTarget {
                server: RexServerUri::parse(&self.server)?,
                rex_block_id: RexBlockId::parse(&self.block)?,
            },
            harness: self.harness,
            rex_session_id: RexSessionId(self.rex_session_id),
            rex_instance_id: RexInstanceId(self.rex_instance_id),
            harness_pid: self.harness_pid,
            harness_started_at_ms: self.harness_started_at_ms,
            program_name: self.program_name,
            owner_uid,
            bound_at_ms: self.bound_at_ms,
        })
    }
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
    pub const ALL: [Self; 3] = [Self::Inbox, Self::Approval, Self::Combined];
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
    /// Surely empty: nothing, or only the program's own suggestion.
    Empty,
    NonEmpty,
    /// Exactly one of our lines and nothing else, left there without its Enter.
    HoldsOurLine(RexNudgeKind),
    /// The program works, whatever stands in its input line.
    ProgramWorking,
    /// No recorded shape: a menu, a question, another view, or a new version of the program.
    Unrecognized,
}
/// The two states of an input line in which our line may be submitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadyInputLine {
    Empty,
    /// Only Enter is missing.
    HoldsOurLine(RexNudgeKind),
}
/// What the last look before typing found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReadyPane {
    pub(crate) line: ReadyInputLine,
    /// Somebody had the pane in front, and it was quiet for long enough.
    pub(crate) watched: bool,
}
/// All that the Router ever types into a pane. Rex writes one of these in one step, so no key of
/// the owner can land inside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RexKeys {
    LineAndEnter(RexNudgeKind),
    Line(RexNudgeKind),
    Enter,
}
/// The chat that a run of a program shows at this moment. The owner can change it inside the run,
/// with `/clear` or `/resume`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenChat {
    Is(workspace_ids::SessionId),
    /// This program tells nobody.
    NeverTold,
    /// This program tells it, but there was no answer for this run.
    NoAnswer,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RexNudgeOutcome {
    /// The line that was submitted. It can be an earlier one that still lacked its Enter.
    Nudged(RexNudgeKind),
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
    ProgramWorking,
    StoppedWithError,
    OtherChatOpen,
    OpenChatUnknown,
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
    /// Rex answered in a shape we do not know; the field that was missing or odd.
    ProtocolError(&'static str),
    /// Rex before API revision 41 cannot send a paste and Enter in one step.
    RexTooOld,
    /// Our line was typed, but the input line did not hold exactly it, so Enter was not pressed.
    LineLeftUnsent,
    QueueFull,
    NotAdmitted,
    /// The Router could not look up whether the chat is admitted.
    AdmissionUnknown,
    InvalidPeer,
    OtherProgramInPane,
    ChatNotInPane,
    /// The program shows another chat than the one that asks.
    OtherChatOpen,
    OpenChatUnknown,
    /// The chat is bound to another pane, whose program still runs.
    OpenInAnotherPane,
    /// The system did not say in time whether the chat's program still runs.
    ProcessUnknown,
}
impl RexUnavailableReason {
    /// Whether a failed check left the announcing chat's presence unresolved.
    #[must_use]
    pub const fn leaves_presence_uncertain(self) -> bool {
        match self {
            Self::InvalidSocketPermissions
            | Self::RexBinaryMissing
            | Self::ServerUnreachable
            | Self::Timeout
            | Self::RexTooOld
            | Self::AdmissionUnknown
            | Self::OpenChatUnknown
            | Self::ProcessUnknown => true,
            Self::ProtocolError(field) => !matches!(field.as_bytes(), b"REX_SERVER" | b"REX_BLOCK"),
            Self::FeatureDisabled
            | Self::NoBinding
            | Self::ServerRestarted
            | Self::BlockClosed
            | Self::NonTerminalBlock
            | Self::LineLeftUnsent
            | Self::QueueFull
            | Self::NotAdmitted
            | Self::InvalidPeer
            | Self::OtherProgramInPane
            | Self::ChatNotInPane
            | Self::OtherChatOpen
            | Self::OpenInAnotherPane => false,
        }
    }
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
