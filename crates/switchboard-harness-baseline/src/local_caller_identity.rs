//! What a program's signature and chat identity would mean for a local tool call.
//! None of these observations authorizes the call.
use crate::router_descent::{RunningProgram, is_claude};
use serde_json::{Map, Value};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ObservedRunKey {
    pub process: i32,
    pub started_seconds: u64,
    pub started_microseconds: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObservedSignatureCategory {
    Platform,
    DeveloperId,
    Other(u32),
    Unsupported,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObservedProcessSignature {
    pub status_flags: u32,
    pub category: ObservedSignatureCategory,
    pub team_id: Option<String>,
    pub identifier: Option<String>,
    pub cdhash_hex: Option<String>,
    pub entitlement_keys: Vec<String>,
    pub has_non_empty_der_entitlements: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KnownInteractiveProgram {
    Claude,
    Codex,
    Antigravity,
    CursorNode,
    CursorApp,
}

impl KnownInteractiveProgram {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
            Self::CursorNode => "cursor_node",
            Self::CursorApp => "cursor_app",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProgramClassification {
    Verified {
        program: KnownInteractiveProgram,
    },
    WeakSignaturePerRun {
        program: KnownInteractiveProgram,
        rights_note: &'static str,
    },
    ForbiddenRights {
        program: KnownInteractiveProgram,
        detail: String,
    },
    Unrecognized {
        reason: String,
    },
}

impl ProgramClassification {
    pub fn program(&self) -> Option<KnownInteractiveProgram> {
        match self {
            Self::Verified { program }
            | Self::WeakSignaturePerRun { program, .. }
            | Self::ForbiddenRights { program, .. } => Some(*program),
            Self::Unrecognized { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClaudeRunSessionClaim {
    Matched {
        session_id: String,
        conflicting_live_pids: Vec<i32>,
    },
    StaleStartTime {
        recorded_seconds: u64,
        expected_seconds: u64,
    },
    MissingProcStart {
        session_id: Option<String>,
    },
    PidMismatch,
    NotFound,
    Unreadable,
}

impl ClaudeRunSessionClaim {
    pub fn matched_chat(&self) -> Option<&str> {
        match self {
            Self::Matched { session_id, .. } => validate_observed_chat_id(session_id),
            Self::StaleStartTime { .. }
            | Self::MissingProcStart { .. }
            | Self::PidMismatch
            | Self::NotFound
            | Self::Unreadable => None,
        }
    }
}

pub fn classify_program_signature(sig: &ObservedProcessSignature) -> ProgramClassification {
    use KnownInteractiveProgram as Program;
    use ObservedSignatureCategory::DeveloperId;
    let program = match (
        sig.category,
        sig.team_id.as_deref(),
        sig.identifier.as_deref(),
    ) {
        (DeveloperId, Some("Q6L2SF6YDW"), Some("com.anthropic.claude-code")) => Program::Claude,
        (DeveloperId, Some("2DC432GLL2"), Some("codex")) => Program::Codex,
        (DeveloperId, Some("EQHXZ8M8AV"), Some("cli")) => Program::Antigravity,
        (DeveloperId, Some("HX7739G8FX"), Some("node")) => {
            return ProgramClassification::WeakSignaturePerRun {
                program: Program::CursorNode,
                rights_note: "node runtime permits debugger and dyld environment injection; requires per-run approval",
            };
        }
        (DeveloperId, Some("VDXQ22DGB9"), Some("com.todesktop.230313mzl4w4u92")) => {
            return ProgramClassification::WeakSignaturePerRun {
                program: Program::CursorApp,
                rights_note: "desktop app without wire chat id; requires per-run approval",
            };
        }
        (category, team, identifier) => {
            return ProgramClassification::Unrecognized {
                reason: format!("{category:?} team={team:?} identifier={identifier:?}"),
            };
        }
    };
    // CS_VALID and CS_RUNTIME required. Reject ad-hoc, linker-signed, get-task-allow,
    // invalid-allowed and debugged processes.
    const REQUIRED: u32 = 0x1 | 0x10000;
    const FORBIDDEN: u32 = 0x2 | 0x20000 | 0x4 | 0x20 | 0x10000000;
    if sig.status_flags & (REQUIRED | FORBIDDEN) != REQUIRED {
        return ProgramClassification::ForbiddenRights {
            program,
            detail: format!("status {:#x}", sig.status_flags),
        };
    }
    for key in &sig.entitlement_keys {
        let forbidden = match key.as_str() {
            "com.apple.security.get-task-allow"
            | "com.apple.security.cs.allow-dyld-environment-variables"
            | "com.apple.security.cs.debugger"
            | "<unparseable-xml-entitlements>" => true,
            "com.apple.security.cs.disable-library-validation" => program != Program::Claude,
            _ => false,
        };
        if forbidden {
            return ProgramClassification::ForbiddenRights {
                program,
                detail: key.clone(),
            };
        }
    }
    ProgramClassification::Verified { program }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NestedAgentAncestor {
    pub program: String,
    pub process: i32,
}

pub fn nested_agent_ancestor(programs: &[RunningProgram<'_>]) -> Option<NestedAgentAncestor> {
    programs
        .iter()
        .skip(1)
        .filter(|p| p.is_of_this_user && p.name != "codex-router")
        .find_map(|p| {
            let program = if is_claude(p) {
                "claude"
            } else if matches!(p.name, "codex" | "agy" | "cursor-agent") {
                p.name
            } else if p.file.is_some_and(|file| {
                file.ancestors()
                    .skip(1)
                    .any(|parent| parent.ends_with("cursor-agent/versions"))
            }) {
                "cursor-agent"
            } else {
                return None;
            };
            Some(NestedAgentAncestor {
                program: program.to_owned(),
                process: p.process,
            })
        })
}

pub fn validate_observed_chat_id(raw: &str) -> Option<&str> {
    (!raw.is_empty() && raw.len() <= 4096 && !raw.contains('\0')).then_some(raw)
}

fn chat_field(meta: &Map<String, Value>, key: &str) -> Option<String> {
    validate_observed_chat_id(meta.get(key)?.as_str()?).map(str::to_owned)
}

pub fn extract_codex_chat_id(meta: &Map<String, Value>) -> Option<String> {
    chat_field(meta, "threadId")
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AntigravityChatIds {
    pub root_conversation_id: Option<String>,
    pub conversation_id: Option<String>,
}

impl AntigravityChatIds {
    pub fn effective_chat_id(&self) -> Option<&str> {
        self.root_conversation_id
            .as_deref()
            .or(self.conversation_id.as_deref())
    }
    pub fn source(&self) -> &'static str {
        if self.root_conversation_id.is_some() {
            "antigravity_meta_root_conversation_id"
        } else {
            "antigravity_meta_conversation_id"
        }
    }
}
pub fn extract_antigravity_chat_ids(meta: &Map<String, Value>) -> AntigravityChatIds {
    AntigravityChatIds {
        root_conversation_id: chat_field(meta, "antigravity.google/root_conversation_id"),
        conversation_id: chat_field(meta, "antigravity.google/conversation_id"),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OldCallerAnswer {
    BelievedAdmittedChat { session_id: String },
    UnprovenToolAllowed,
    UnprovenDecidedByTool,
    UnprovenWillBeRefused,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ShadowRefusalReason {
    ObservationTimedOut {
        detail: String,
    },
    ConnectionHolderUnknown {
        detail: String,
    },
    SignatureUnavailable {
        detail: String,
    },
    UnrecognizedProgram {
        reason: String,
    },
    ForbiddenSignatureOrRights {
        program: &'static str,
        detail: String,
    },
    NestedBelowAgentChat {
        ancestor_program: String,
        ancestor_pid: i32,
    },
    MissingChatIdentity {
        program: &'static str,
        detail: String,
    },
    ConflictingChatRuns {
        program: &'static str,
        chat_id: String,
        other_pids: Vec<i32>,
    },
    ChatNotAdmitted {
        program: &'static str,
        chat_id: String,
    },
    ClaimedSessionMismatch {
        observed_chat_id: String,
        claimed_session_id: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ShadowVerdict {
    WouldAllow {
        program: &'static str,
        chat_id: String,
        admitted_session_id: String,
    },
    WouldRequirePerRunApproval {
        program: &'static str,
        rights_note: &'static str,
    },
    WouldRefuse(ShadowRefusalReason),
}

pub struct ShadowEvidence<'a> {
    pub classification: Result<&'a ProgramClassification, ShadowRefusalReason>,
    pub nested: Option<NestedAgentAncestor>,
    pub chat_id: Option<&'a str>,
    pub missing_reason: &'a str,
    pub conflicts: &'a [i32],
    pub admitted: Option<&'a str>,
    pub claimed: Option<&'a str>,
}

pub fn evaluate_shadow_verdict(evidence: &ShadowEvidence<'_>) -> ShadowVerdict {
    use ShadowRefusalReason as Why;
    use ShadowVerdict::WouldRefuse;
    let class = match &evidence.classification {
        Ok(class) => class,
        Err(reason) => return WouldRefuse(reason.clone()),
    };
    let program = match class {
        ProgramClassification::Unrecognized { reason } => {
            return WouldRefuse(Why::UnrecognizedProgram {
                reason: reason.clone(),
            });
        }
        ProgramClassification::ForbiddenRights { program, detail } => {
            return WouldRefuse(Why::ForbiddenSignatureOrRights {
                program: program.as_str(),
                detail: detail.clone(),
            });
        }
        ProgramClassification::WeakSignaturePerRun { program, .. }
        | ProgramClassification::Verified { program } => program.as_str(),
    };
    if let Some(ancestor) = &evidence.nested {
        return WouldRefuse(Why::NestedBelowAgentChat {
            ancestor_program: ancestor.program.clone(),
            ancestor_pid: ancestor.process,
        });
    }
    if let ProgramClassification::WeakSignaturePerRun { rights_note, .. } = class {
        return ShadowVerdict::WouldRequirePerRunApproval {
            program,
            rights_note,
        };
    }
    let Some(chat) = evidence.chat_id else {
        return WouldRefuse(Why::MissingChatIdentity {
            program,
            detail: evidence.missing_reason.to_owned(),
        });
    };
    let chat_id = chat.to_owned();
    if !evidence.conflicts.is_empty() {
        return WouldRefuse(Why::ConflictingChatRuns {
            program,
            chat_id,
            other_pids: evidence.conflicts.to_vec(),
        });
    }
    let Some(admitted) = evidence.admitted else {
        return WouldRefuse(Why::ChatNotAdmitted { program, chat_id });
    };
    if let Some(claimed) = evidence.claimed
        && claimed != chat
    {
        return WouldRefuse(Why::ClaimedSessionMismatch {
            observed_chat_id: chat_id,
            claimed_session_id: claimed.to_owned(),
        });
    }
    ShadowVerdict::WouldAllow {
        program,
        chat_id,
        admitted_session_id: admitted.to_owned(),
    }
}

pub fn disagrees_with_old_answer(old: &OldCallerAnswer, new: &ShadowVerdict) -> bool {
    match old {
        OldCallerAnswer::BelievedAdmittedChat { session_id } => {
            !matches!(new,ShadowVerdict::WouldAllow{admitted_session_id,..} if admitted_session_id==session_id)
        }
        OldCallerAnswer::UnprovenToolAllowed => !matches!(new, ShadowVerdict::WouldAllow { .. }),
        // The tool's decision is still pending. Keep every such comparison visible.
        OldCallerAnswer::UnprovenDecidedByTool => true,
        OldCallerAnswer::UnprovenWillBeRefused => matches!(new, ShadowVerdict::WouldAllow { .. }),
    }
}

#[cfg(test)]
#[path = "local_caller_identity_test.rs"]
mod tests;
