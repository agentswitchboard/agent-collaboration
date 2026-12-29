//! Qualified Claude command metadata and final-Text invocation preparation.

use crate::selected_skill_content::{selected_text, token_ranges};
use acp_client_runtime::{
    CompactionTrigger, NoAnswerCarrier, PreparedCompact, ProviderBehavior, ProviderCommand,
    ProviderCompactionHint, ProviderError, ProviderFacts, ProviderUpdate, UnansweredAskKind,
};
use session_event_model::{
    PromptContent, ProviderSkill, ProviderSkillScope, ProviderSubmission, SkillInvocationName,
    SkillRowError, SkillRowErrorReason, SkillSourceError, SkillView,
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
pub enum ClaudeSkillSource {
    Annotated,
    Unavailable(SkillSourceError),
}

/// Names the servers of the person's settings that a session's own set stands in for.
type OtherServers = Box<dyn Fn() -> Vec<String> + Send + Sync>;

pub struct ClaudeAcpBehavior {
    source: ClaudeSkillSource,
    beside: Option<OtherServers>,
}
impl ClaudeAcpBehavior {
    pub fn new(source: ClaudeSkillSource) -> Self {
        Self {
            source,
            beside: None,
        }
    }

    /// Sessions run on settings that already have the Router's tools, from the servers that
    /// `servers` names. Each session is started without those, so it has the tools once. It is
    /// asked at each start, because the person can change the settings.
    #[must_use]
    pub fn beside(mut self, servers: impl Fn() -> Vec<String> + Send + Sync + 'static) -> Self {
        self.beside = Some(Box::new(servers));
        self
    }
}

impl ProviderBehavior for ClaudeAcpBehavior {
    fn initialization_authentication(
        &self,
    ) -> acp_client_runtime::ProviderInitializationAuthentication {
        acp_client_runtime::ProviderInitializationAuthentication::NotRequested
    }
    fn can_reuse_setting_confirmation(
        &self,
        _kind: provider_session_machines::ProviderSettingKind,
    ) -> bool {
        // Only the qualified stock integration establishes per-query settings scope.
        matches!(self.source, ClaudeSkillSource::Annotated)
    }
    fn own_turn_signal(
        &self,
        update: &serde_json::Value,
    ) -> Option<acp_client_runtime::OwnTurnSignal> {
        use acp_client_runtime::OwnTurnSignal;
        match update.get("sessionUpdate")?.as_str()? {
            "agent_message_chunk" | "agent_thought_chunk" | "tool_call" => {
                Some(OwnTurnSignal::Works)
            }
            // claude-agent-acp names who caused a result: a background task, another agent.
            "usage_update" => update
                .pointer("/_meta/_claude~1origin")
                .is_some_and(serde_json::Value::is_object)
                .then_some(OwnTurnSignal::Ended),
            _ => None,
        }
    }
    fn model_metadata_source(&self) -> acp_client_runtime::ModelMetadataSource {
        acp_client_runtime::ModelMetadataSource::SessionMetadata
    }
    fn decode_model_metadata(
        &self,
        value: &serde_json::Value,
    ) -> provider_session_machines::ModelReasoningMetadata {
        crate::model_reasoning_metadata::decode_claude_models(value)
    }
    fn auto_permission_mode(&self) -> acp_client_runtime::AutoPermissionMode {
        // Claude's own `auto` realizes Router auto. claude-agent-acp offers `auto`
        // only for a model that supports it, and lands a requested `auto` on
        // `acceptEdits` otherwise; that answer is accepted and reported.
        acp_client_runtime::AutoPermissionMode {
            realized_by: Some("auto"),
            fallback: Some("acceptEdits"),
            realization: acp_client_runtime::AutoRealization::Unknown,
            stand_in_reason: None,
        }
    }
    fn observe(&self, update: ProviderUpdate) -> Result<ProviderFacts, ProviderError> {
        let offered_commands = crate::offered_commands::offered_commands(&update, |row| {
            router_annotation(row.metadata.as_ref())
                .is_ok_and(|meta| meta.is_none_or(|meta| meta.get("kind").is_none()))
        });
        if let ClaudeSkillSource::Unavailable(reason) = &self.source {
            return Ok(ProviderFacts {
                offered_commands,
                skill_view: match update {
                    ProviderUpdate::SessionAdmitted | ProviderUpdate::Commands { .. } => {
                        Some(SkillView::Unavailable(reason.clone()))
                    }
                    ProviderUpdate::SessionClosed => Some(SkillView::Unknown),
                    ProviderUpdate::ToolStatus { .. } => None,
                },
                compaction: None,
            });
        }
        let mut facts = ProviderFacts {
            offered_commands,
            ..Default::default()
        };
        match update {
            ProviderUpdate::SessionAdmitted | ProviderUpdate::SessionClosed => {
                facts.skill_view = Some(SkillView::Unknown)
            }
            ProviderUpdate::Commands { commands, metadata } => {
                facts.skill_view = Some(classify_commands(commands, metadata.as_ref()))
            }
            ProviderUpdate::ToolStatus {
                tool_id,
                status,
                metadata,
            } => {
                if let Some(marker) = metadata
                    .as_ref()
                    .and_then(|meta| meta.get("contextCompaction"))
                {
                    if marker.get("version").and_then(serde_json::Value::as_u64) != Some(1) {
                        return Err(ProviderError::MalformedMetadata);
                    }
                    let trigger = match marker.get("trigger") {
                        None => CompactionTrigger::Unlabelled,
                        Some(serde_json::Value::String(value)) if value == "manual" => {
                            CompactionTrigger::Manual
                        }
                        Some(serde_json::Value::String(value)) if value == "automatic" => {
                            CompactionTrigger::Automatic
                        }
                        Some(_) => return Err(ProviderError::MalformedMetadata),
                    };
                    facts.compaction = Some(ProviderCompactionHint {
                        tool_id,
                        status,
                        trigger,
                    });
                }
            }
        }
        Ok(facts)
    }

    fn prepare(&self, submission: ProviderSubmission) -> Result<Vec<PromptContent>, ProviderError> {
        if submission.selected.is_empty() {
            return Ok(submission.content);
        }
        if matches!(self.source, ClaudeSkillSource::Unavailable(_)) {
            return Err(ProviderError::SourceUnavailable);
        }
        let (text_index, text, names) = selected_text(&submission)?;
        if names.len() != 1 {
            return Err(ProviderError::Unsupported);
        }
        let name = names
            .into_iter()
            .next()
            .ok_or(ProviderError::InvalidSelection)?;
        let token = token_ranges(text, name)
            .into_iter()
            .next_back()
            .ok_or(ProviderError::InvalidSelection)?;
        let prefix = text
            .get(..token.start)
            .ok_or(ProviderError::InvalidSelection)?;
        let suffix = text
            .get(token.end..)
            .ok_or(ProviderError::InvalidSelection)?;
        let command = PromptContent::text(format!("/{name}{suffix}"))
            .map_err(|_| ProviderError::InvalidSelection)?;
        let prefix = if prefix.is_empty() {
            None
        } else {
            Some(PromptContent::text(prefix.into()).map_err(|_| ProviderError::InvalidSelection)?)
        };
        let mut prepared = Vec::with_capacity(submission.content.len() + 1);
        for (index, block) in submission.content.into_iter().enumerate() {
            if index == text_index {
                prepared.extend(prefix.clone());
            } else {
                prepared.push(block);
            }
        }
        prepared.push(command);
        Ok(prepared)
    }

    fn compact(&self) -> Result<PreparedCompact, ProviderError> {
        if matches!(self.source, ClaudeSkillSource::Unavailable(_)) {
            return Err(ProviderError::Unsupported);
        }
        Ok(PreparedCompact::Prompt(vec![
            PromptContent::text("/compact".into()).map_err(|_| ProviderError::Unsupported)?,
        ]))
    }

    /// Session plugins apply in every mode. Only auto receives the permission roots.
    fn session_new_meta(
        &self,
        work_roots: &acp_client_runtime::SessionWorkRoots,
        workspace_plugin_paths: &[std::path::PathBuf],
    ) -> Option<serde_json::Map<String, serde_json::Value>> {
        let mut metadata = serde_json::Map::new();
        let mut router = serde_json::Map::new();
        if work_roots.router_auto {
            let directories = work_roots
                .roots
                .iter()
                .map(|root| root.to_string_lossy())
                .collect::<Vec<_>>();
            router.insert("startMode".into(), "auto".into());
            router.insert(
                "workRootSettings".into(),
                serde_json::json!({"permissions": {"additionalDirectories": directories}}),
            );
        }
        let other = self
            .beside
            .as_ref()
            .map(|servers| servers())
            .unwrap_or_default();
        if !other.is_empty() {
            router.insert("deniedServers".into(), other.into());
        }
        if !router.is_empty() {
            metadata.insert("codexRouter".into(), router.into());
        }
        if !workspace_plugin_paths.is_empty() {
            let plugins = workspace_plugin_paths
                .iter()
                .map(|path| serde_json::json!({"type": "local", "path": path.to_string_lossy()}))
                .collect::<Vec<_>>();
            metadata.insert(
                "claudeCode".into(),
                serde_json::json!({"options": {"plugins": plugins}}),
            );
        }
        (!metadata.is_empty()).then_some(metadata)
    }

    /// Claude's adapter passes a permission error's words to the model. It
    /// reports a question without an answer as the user's own cancel.
    fn no_answer_carrier(&self, ask: UnansweredAskKind) -> NoAnswerCarrier {
        match ask {
            UnansweredAskKind::Permission => NoAnswerCarrier::ErrorCarriesReason,
            UnansweredAskKind::Question => NoAnswerCarrier::CancelledThenMessage,
        }
    }
}

fn classify_commands(
    commands: Vec<ProviderCommand>,
    metadata: Option<&serde_json::Value>,
) -> SkillView {
    let annotation = match router_annotation(metadata) {
        Ok(annotation) => annotation,
        Err(()) => return SkillView::Unavailable(SkillSourceError::MalformedMetadata),
    };
    match annotation.and_then(|meta| meta.get("skillStatus")) {
        None => return SkillView::Unknown,
        Some(serde_json::Value::String(status)) if status == "available" => {}
        Some(serde_json::Value::String(status)) if status == "unavailable" => {
            return SkillView::Unavailable(SkillSourceError::ProviderUnavailable);
        }
        Some(_) => return SkillView::Unavailable(SkillSourceError::MalformedMetadata),
    }
    let mut counts = HashMap::new();
    for command in &commands {
        *counts
            .entry(command.invocation_name.as_str())
            .or_insert(0usize) += 1;
    }
    let mut seen = HashSet::new();
    let mut skills = Vec::new();
    let mut errors = Vec::new();
    for command in &commands {
        if !seen.insert(command.invocation_name.as_str()) {
            continue;
        }
        let kind = router_annotation(command.metadata.as_ref())
            .map(|annotation| annotation.and_then(|meta| meta.get("kind")));
        let reason = if counts
            .get(command.invocation_name.as_str())
            .copied()
            .unwrap_or(0)
            > 1
        {
            Some(SkillRowErrorReason::AmbiguousName)
        } else {
            match kind {
                Err(()) => Some(SkillRowErrorReason::MalformedMetadata),
                Ok(None) => continue,
                Ok(Some(serde_json::Value::String(kind))) if kind == "skill" => None,
                Ok(Some(serde_json::Value::String(_))) => {
                    Some(SkillRowErrorReason::UnrecognizedMetadata)
                }
                Ok(Some(_)) => Some(SkillRowErrorReason::MalformedMetadata),
            }
        };
        if let Some(reason) = reason {
            errors.push(SkillRowError {
                advertised_name: command.invocation_name.clone(),
                reason,
            });
            continue;
        }
        match SkillInvocationName::new(command.invocation_name.clone()) {
            Ok(invocation_name) => skills.push(ProviderSkill {
                invocation_name,
                description: command.description.clone(),
                scope: ProviderSkillScope::System,
            }),
            Err(_) => errors.push(SkillRowError {
                advertised_name: command.invocation_name.clone(),
                reason: SkillRowErrorReason::MalformedMetadata,
            }),
        }
    }
    SkillView::Available { skills, errors }
}

fn router_annotation(
    metadata: Option<&serde_json::Value>,
) -> Result<Option<&serde_json::Map<String, serde_json::Value>>, ()> {
    match metadata {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::Object(metadata)) => match metadata.get("codexRouter") {
            None => Ok(None),
            Some(serde_json::Value::Object(annotation)) => Ok(Some(annotation)),
            Some(_) => Err(()),
        },
        Some(_) => Err(()),
    }
}

#[cfg(test)]
#[path = "claude_behavior_test.rs"]
mod tests;
