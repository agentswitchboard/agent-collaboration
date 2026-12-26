//! Version two tools for session discovery and direct settings changes.
use crate::object_reader::{wire_enum, wire_object};
use crate::{ReadContractVersion, UnavailableReason};
pub use switchboard_session_payloads::session_client::{
    ActionAvailability, ActionReason, AgentCommand, AgentEndpoint, AgentLoadState, AgentMode,
    AgentModel, AgentProgram, AgentSkill, AttachmentLimits, Catalogue, ClientSetting, Confirmed,
    SessionActions, SessionCapabilities, SessionChoices, SettingReason, SettingRefusal,
    SettingsChange, SkillsNote, StartAgent, StartOptions,
};
use workspace_ids::SessionReadAddress;

wire_object! {
    pub struct CapabilitiesRequest {
        pub address: SessionReadAddress,
        pub read_version: ReadContractVersion,
    }
}

#[derive(
    Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(untagged)]
pub enum ClientReply<T> {
    Answer(T),
    End(ClientEnding),
}
wire_enum! { pub enum ClientEnding { Refused, Unavailable { reason: UnavailableReason } } }

wire_object! {
    pub struct StartOptionsRequest {
        pub workspace_id: workspace_ids::WorkspaceId,
        pub read_version: ReadContractVersion,
    }
}

wire_object! {
    pub struct SettingsChangeRequest {
        pub address: SessionReadAddress,
        pub read_version: ReadContractVersion,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub model: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub effort: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub mode: Option<String>,
    }
}

pub type CapabilitiesResponse = ClientReply<SessionCapabilities>;
pub type StartOptionsResponse = ClientReply<StartOptions>;
pub type SettingsChangeResponse = ClientReply<SettingsChange>;

pub use switchboard_session_payloads::session_client::{FileFilter, FileResults};

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct FileLimit(u8);
impl schemars::JsonSchema for FileLimit {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "FileLimit".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"type":"integer","minimum":1,"maximum":100})
    }
}
impl TryFrom<u8> for FileLimit {
    type Error = &'static str;
    fn try_from(value: u8) -> Result<Self, Self::Error> {
        (1..=100)
            .contains(&value)
            .then_some(Self(value))
            .ok_or("limit must be 1 through 100")
    }
}
impl From<FileLimit> for u8 {
    fn from(limit: FileLimit) -> Self {
        limit.0
    }
}
wire_object! {
    pub struct FilesFindRequest {
        pub address: SessionReadAddress,
        pub query:String,
        pub kind:FileFilter,
        pub limit:FileLimit,
        pub read_version:ReadContractVersion,
    }
}
pub type FilesFindResponse = ClientReply<FileResults>;
