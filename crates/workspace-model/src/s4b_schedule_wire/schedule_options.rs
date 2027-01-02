use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FreshSessionLaunchConfig {
    pub endpoint_id: String,
    pub working_directory: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
}
impl FreshSessionLaunchConfig {
    pub fn valid(&self) -> bool {
        matches!(
            self.endpoint_id.as_str(),
            "codex-local" | "claude-local" | "antigravity-local" | "cursor-local"
        ) && self
            .working_directory
            .as_ref()
            .is_none_or(|cwd| cwd.starts_with('/') && !cwd.contains(char::is_control))
            && [&self.model, &self.effort]
                .into_iter()
                .flatten()
                .all(|v| !v.trim().is_empty() && !v.contains(char::is_control))
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RunSessionMode {
    ExistingSession,
    OwnThread,
    FreshSessionPerRun,
}
impl RunSessionMode {
    pub fn stored(self) -> &'static str {
        match self {
            Self::OwnThread => "own_thread",
            Self::ExistingSession => "existing_session",
            Self::FreshSessionPerRun => "fresh_session_per_run",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstructionView {
    pub instruction_id: super::InstructionId,
    pub name: crate::PostText,
    pub revision: u32,
    pub body: crate::PostText,
    pub creator: super::ScheduleCreatorView,
}
