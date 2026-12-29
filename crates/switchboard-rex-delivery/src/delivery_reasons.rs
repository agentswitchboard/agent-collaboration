//! One plain sentence for each way a try can end. The reader is the owner or the chat itself.
use crate::domain::{
    RexCoalesced, RexNudgeOutcome as Outcome, RexSkipReason as Skip,
    RexUnavailableReason as Failure,
};
use std::fmt::{Display, Formatter, Result};

const OTHER_CHAT_OPEN: &str = "another chat is open in this pane";
const OPEN_CHAT_UNKNOWN: &str = "the program does not say which chat is open in this pane";

impl Display for Outcome {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> Result {
        match self {
            Self::Nudged(_) => formatter.write_str("the line was sent"),
            Self::SkippedForegroundMismatch(reason) => reason.fmt(formatter),
            Self::SkippedCoalesced(RexCoalesced::AlreadyNudged) => {
                formatter.write_str("the chat was already told")
            }
            Self::SkippedCoalesced(RexCoalesced::CooldownActive) => {
                formatter.write_str("the chat was told a moment ago")
            }
            Self::Unavailable(reason) => reason.fmt(formatter),
        }
    }
}

impl Display for Skip {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> Result {
        formatter.write_str(match self {
            Self::PaneExited => "the program in the pane has ended",
            Self::HarnessExitedOrReused => "the chat's program has ended",
            Self::ForegroundPidMismatch => "another program runs in the pane at the moment",
            Self::ForegroundUidMismatch => "the program in the pane runs as another user",
            Self::ShellInForeground => "the pane shows a shell at the moment",
            Self::HarnessNameMismatch => "the pane runs another program than the chat's",
            Self::PasswordPrompt => "the pane asks for a password",
            Self::CookedShellMode => "the pane is not ready for a chat's input",
            Self::KeyboardDisabled => "the pane takes no keys at the moment",
            Self::BlockedOnUserPrompt => "the chat waits for an answer from its owner",
            Self::UnknownProgramStatus => {
                "the chat reports a status that this Router does not know"
            }
            Self::FocusedByClient => "somebody looks at the pane",
            Self::ComposerNonEmpty => "something is typed in the chat's input line",
            Self::ComposerUnrecognized => {
                "the chat shows a menu, a question or a screen that this Router does not know"
            }
            Self::ProgramWorking => "the chat works and takes no new line until it is done",
            Self::StoppedWithError => "the chat's last turn ended with an error",
            Self::OtherChatOpen => OTHER_CHAT_OPEN,
            Self::OpenChatUnknown => OPEN_CHAT_UNKNOWN,
            Self::QuietWindowPending => "somebody looks at the pane, so the Router waits a moment",
        })
    }
}

impl Display for Failure {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> Result {
        formatter.write_str(match self {
            Self::FeatureDisabled => {
                "messages to chats in Rex are switched off (rex_fallback.enabled in settings.jsonc)"
            }
            Self::NoBinding => "the Router does not know the chat's pane",
            Self::InvalidSocketPermissions => {
                "Rex's socket or its folder is open to other users of this Mac"
            }
            Self::RexBinaryMissing => {
                "the Rex program was not found, or others than its owner can change it"
            }
            Self::ServerUnreachable => "Rex does not answer",
            Self::ServerRestarted => "Rex was restarted",
            Self::BlockClosed => "the pane was closed or moved",
            Self::NonTerminalBlock => "the pane is not a terminal",
            Self::Timeout => "Rex did not answer in time",
            Self::ProtocolError(field) => {
                return write!(
                    formatter,
                    "Rex answered in a form that this Router does not know ({field})"
                );
            }
            Self::RexTooOld => "this Rex is too old for messages; update Rex",
            Self::LineLeftUnsent => {
                "the line was typed but not sent, because the input line changed meanwhile"
            }
            Self::QueueFull => "too many messages wait at once",
            Self::NotAdmitted => "the chat is not admitted on this Mac",
            Self::AdmissionUnknown => "the Router could not look up whether the chat is admitted",
            Self::InvalidPeer => "the request does not come from this Mac's owner",
            Self::OtherProgramInPane => "the pane runs another program than the chat's",
            Self::ChatNotInPane => "the chat does not run in the pane it names",
            Self::OtherChatOpen => OTHER_CHAT_OPEN,
            Self::OpenChatUnknown => OPEN_CHAT_UNKNOWN,
            Self::ProcessUnknown => {
                "this Mac did not say in time whether the chat's program still runs"
            }
            Self::OpenInAnotherPane => "the chat is open in another pane, which still runs",
        })
    }
}
