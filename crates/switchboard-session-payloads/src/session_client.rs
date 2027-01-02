//! Session choices, available actions and the confirmed outcome of a settings change.
use crate::object_reader::{wire_object, wire_string_enum};

wire_string_enum! {
    #[derive(Copy)]
    pub enum AgentProgram { Claude, Cursor, Antigravity, Codex }
}
wire_string_enum! {
    #[derive(Copy)]
    pub enum AgentLoadState { Loaded, NotLoaded }
}
wire_string_enum! {
    #[derive(Copy)]
    pub enum SkillsNote { AgentDoesNotTellThemApart, Unreadable }
}
wire_string_enum! {
    #[derive(Copy)]
    pub enum ActionReason { NotOpen, NotLoaded, AgentCannot, NotDriver, NotOwner, NoCatalogue, RouterNotConnected }
}

#[derive(
    Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ActionAvailability {
    Yes(Confirmed),
    No(ActionReason),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(into = "bool")]
pub struct Confirmed;

impl schemars::JsonSchema for Confirmed {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Confirmed".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"type":"boolean","const":true})
    }
}

impl From<Confirmed> for bool {
    fn from(_: Confirmed) -> Self {
        true
    }
}
impl<'de> serde::Deserialize<'de> for Confirmed {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if <bool as serde::Deserialize>::deserialize(deserializer)? {
            Ok(Self)
        } else {
            Err(serde::de::Error::custom("expected true"))
        }
    }
}

wire_object! {
    pub struct SessionActions {
        pub change_settings: ActionAvailability,
        pub fork: ActionAvailability,
        pub compact: ActionAvailability,
        pub find_files: ActionAvailability,
        pub attach: ActionAvailability,
    }
}

wire_object! {
    #[derive(Default)]
    pub struct SessionChoices {
        #[serde(skip_serializing_if = "Option::is_none")]
        pub model: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub effort: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub mode: Option<String>,
    }
}

wire_object! {
    pub struct AgentModel {
        pub id: String,
        pub name: String,
        pub efforts: Vec<String>,
    }
}

wire_object! {
    pub struct AgentMode {
        pub id: String,
        pub name: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        pub requires_full_access_approval: bool,
    }
}

wire_object! {
    pub struct AgentSkill {
        pub name: String,
        pub description: String,
    }
}

wire_object! {
    pub struct AgentCommand {
        pub name: String,
        pub description: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub input_hint: Option<String>,
    }
}

/// Maximum JSON-RPC frame carried by the ACP transport.
pub const MAX_ACP_FRAME_BYTES: usize = 64 * 1024 * 1024;
/// Router limit on one decoded attachment, independent of provider limits.
pub const MAX_ATTACHMENT_BYTES: u64 = 10 * 1024 * 1024;

/// A single display name, never a path supplied by a sender or a saved row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AttachmentName<'a>(&'a str);

impl<'a> AttachmentName<'a> {
    pub fn parse(value: &'a str) -> Option<Self> {
        if value.is_empty()
            || value.len() > 200
            || matches!(value, "." | "..")
            || value.contains(['/', '\\'])
            || value.chars().any(char::is_control)
        {
            return None;
        }
        Some(Self(value))
    }

    #[must_use]
    pub fn as_str(self) -> &'a str {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttachmentMediaType {
    Png,
    Jpeg,
    Gif,
    Webp,
    Pdf,
}

impl AttachmentMediaType {
    /// Order used when advertising the agent's attachment capabilities.
    pub const ALL: [Self; 5] = [Self::Png, Self::Jpeg, Self::Gif, Self::Webp, Self::Pdf];

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|media| media.as_str() == value)
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::Webp => "image/webp",
            Self::Pdf => "application/pdf",
        }
    }
}

wire_object! {
    pub struct AttachmentLimits {
        pub media_types: Vec<String>,
        pub max_bytes: u64,
        pub measured: bool,
        pub max_count: u32,
    }
}

wire_object! {
    pub struct SessionCapabilities {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub current_account_label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub account_switch_supported: Option<bool>,
        pub agent_program: AgentProgram,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub agent_version: Option<String>,
        #[serde(skip_serializing_if="Option::is_none")]
        pub working_directory: Option<String>,
        pub state: AgentLoadState,
        pub current: SessionChoices,
        pub models: Vec<AgentModel>,
        pub modes: Vec<AgentMode>,
        pub skills: Vec<AgentSkill>,
        pub commands: Vec<AgentCommand>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub skills_note: Option<SkillsNote>,
        pub attachments: AttachmentLimits,
        pub can: SessionActions,
    }
}

wire_string_enum! {
    #[derive(Copy)]
    pub enum Catalogue { LastSeen, None }
}
wire_object! {
    pub struct AgentEndpoint {
        pub service_id: String,
        pub endpoint_id: String,
    }
}

wire_object! {
    pub struct StartAgent {
        pub agent_program: AgentProgram,
        pub endpoint: AgentEndpoint,
        pub modes: Vec<AgentMode>,
        pub models: Vec<AgentModel>,
        pub catalogue: Catalogue,
    }
}

wire_object! {
    pub struct StartOptions {
        pub agents: Vec<StartAgent>,
        pub folders: Vec<String>,
        pub folders_truncated: bool,
    }
}

wire_string_enum! {
    #[derive(Copy)]
    pub enum ClientSetting { Model, Effort, Mode }
}
wire_string_enum! {
    #[derive(Copy)]
    pub enum SettingReason { NotOpen, NotOffered, NeedsApproval, AgentRefused, TurnRunning, NotKnown }
}
wire_object! {
    pub struct SettingRefusal {
        pub setting: ClientSetting,
        pub reason: SettingReason,
        pub detail: String,
    }
}

wire_object! {
    pub struct SettingsChange {
        pub applied: SessionChoices,
        pub current: SessionChoices,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub refused: Option<SettingRefusal>,
    }
}

wire_string_enum! { #[derive(Copy)] pub enum FileFilter { File, Directory, Any } }
wire_string_enum! { #[derive(Copy)] pub enum FileKind { File, Directory } }
wire_string_enum! { #[derive(Copy)] pub enum FileStop { Entries, Time } }
wire_string_enum! { #[derive(Copy)] pub enum FileRefusal { FolderMissing } }
wire_object! { pub struct FileEntry { pub path:String, pub kind:FileKind } }
#[derive(
    Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(untagged, deny_unknown_fields)]
pub enum FileResults {
    Found {
        entries: Vec<FileEntry>,
        truncated: bool,
        #[serde(rename = "stoppedBy", skip_serializing_if = "Option::is_none")]
        stopped_by: Option<FileStop>,
    },
    Refused {
        refused: FileRefusal,
    },
}
