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
