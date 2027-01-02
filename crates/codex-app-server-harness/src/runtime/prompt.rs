//! Prepare provider-neutral submissions and encode the inputs at hand-over.
use crate::session::skills::SkillPaths;
use serde_json::{Value, json};
use session_event_model::{PreparedPrompt, PromptContent, PromptEmbeddedSource, ProviderTurnInput};
use std::collections::HashSet;
use switchboard_harness_contracts::WorkOfferRefusal;

#[derive(Debug, Eq, PartialEq, thiserror::Error)]
pub enum PromptPrepareError {
    #[error("{0}")]
    InvalidSelection(String),
    #[error("{0}")]
    Unsupported(String),
}

fn validate_media(block: &PromptContent) -> Result<(), PromptPrepareError> {
    let message = match block {
        PromptContent::Image { mime_type, .. } => match mime_type.as_str() {
            "image/png" | "image/jpeg" | "image/webp" | "image/gif" => return Ok(()),
            mime => format!(
                "Codex does not support image attachment media type {mime}; use PNG, JPEG, WebP, or GIF."
            ),
        },
        PromptContent::Audio { mime_type, .. } => format!(
            "Codex does not support audio attachments ({}).",
            mime_type.as_str()
        ),
        PromptContent::EmbeddedResource {
            mime_type,
            source: PromptEmbeddedSource::Blob(_),
            ..
        } => {
            let mime = mime_type
                .as_ref()
                .map_or("unspecified binary", |m| m.as_str());
            format!(
                "Codex does not support PDF or binary file attachments ({mime}); attach an image (PNG, JPEG, WebP, or GIF) instead."
            )
        }
        PromptContent::Text { .. }
        | PromptContent::ResourceLink { .. }
        | PromptContent::EmbeddedResource {
            source: PromptEmbeddedSource::Text(_),
            ..
        } => return Ok(()),
    };
    Err(PromptPrepareError::Unsupported(message))
}

pub fn prepare_prompt(input: ProviderTurnInput) -> Result<PreparedPrompt, PromptPrepareError> {
    let ProviderTurnInput::Prompt(submission) = input else {
        return Ok(PreparedPrompt::Compaction {
            blocks: Vec::new().into(),
        });
    };
    if submission.content.is_empty() {
        return Err(PromptPrepareError::Unsupported(
            "Codex needs a prompt or an attachment.".into(),
        ));
    }
    submission.content.iter().try_for_each(validate_media)?;
    let submitted_text = submission.submitted_text();
    let mut blocks = submission.content;
    if !submission.selected.is_empty() {
        let selected: HashSet<_> = submission
            .selected
            .iter()
            .map(|s| s.invocation_name.as_str())
            .collect();
        let mut matched = HashSet::new();
        for block in &mut blocks {
            let PromptContent::Text { text } = block else {
                continue;
            };
            let mut normalized = String::with_capacity(text.as_str().len());
            // Preserve every separator, including indentation and line breaks, in the text.
            for piece in text.as_str().split_inclusive(char::is_whitespace) {
                if let Some(suffix) = piece.strip_prefix(['/', '$'])
                    && let Some(&selected_name) = selected.get(suffix.trim_end())
                {
                    matched.insert(selected_name);
                    normalized.push('$');
                    normalized.push_str(suffix);
                } else {
                    normalized.push_str(piece);
                }
            }
            *block = PromptContent::text(normalized).map_err(|_| {
                PromptPrepareError::InvalidSelection("Codex needs a valid skill invocation.".into())
            })?;
        }
        if let Some(skill) = submission
            .selected
            .iter()
            .find(|s| !matched.contains(s.invocation_name.as_str()))
        {
            let name = skill.invocation_name.as_str();
            return Err(PromptPrepareError::InvalidSelection(format!(
                "Include /{name} or ${name} as a separate word in the prompt to use this skill."
            )));
        }
    }
    Ok(PreparedPrompt::Input {
        blocks: blocks.into(),
        submitted_text,
        selected_skills: submission.selected,
    })
}

fn text_input(text: &str) -> Value {
    json!({"type":"text","text":text,"text_elements":[]})
}

pub(crate) fn encode_input(
    blocks: &[PromptContent],
    skills: &SkillPaths,
) -> Result<Vec<Value>, WorkOfferRefusal> {
    let mut input = Vec::with_capacity(blocks.len());
    let mut invoked = HashSet::new();
    let mut references = Vec::new();
    for block in blocks {
        validate_media(block).map_err(|_| WorkOfferRefusal::PreparationFailed)?;
        input.push(match block {
            PromptContent::Text { text } => {
                for token in text.as_str().split_whitespace() {
                    if let Some(name) = token.strip_prefix('$')
                        && let Some(path) = skills.get(name)
                        && invoked.insert(name)
                    {
                        references.push(json!({"type":"skill","name":name,"path":path}));
                    }
                }
                text_input(text.as_str())
            }
            PromptContent::Image {
                mime_type, data, ..
            } => {
                let url = format!("data:{};base64,{}", mime_type.as_str(), data.as_str());
                json!({"type":"image","url":url})
            }
            PromptContent::ResourceLink { uri, name, .. } => {
                text_input(&format!("{} ({})", name.as_str(), uri.as_str()))
            }
            PromptContent::EmbeddedResource {
                uri,
                source: PromptEmbeddedSource::Text(text),
                ..
            } => text_input(&format!("{}\n{}", uri.as_str(), text.as_str())),
            PromptContent::Audio { .. }
            | PromptContent::EmbeddedResource {
                source: PromptEmbeddedSource::Blob(_),
                ..
            } => return Err(WorkOfferRefusal::PreparationFailed),
        });
    }
    if input.is_empty() {
        return Err(WorkOfferRefusal::PreparationFailed);
    }
    input.extend(references);
    Ok(input)
}

#[cfg(test)]
#[path = "prompt_test.rs"]
mod tests;
