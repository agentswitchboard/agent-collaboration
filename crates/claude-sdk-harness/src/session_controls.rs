//! Out-of-turn commands use a separate bridge so the active reader never loses frames.
use crate::{
    ClaudeSdkClient,
    client::Launch,
    protocol::{BridgeError, Method, Notice},
};
use router_clock::RuntimeClock;
use serde_json::{Value, json};
use session_event_model::{PreparedPrompt, PromptContent, PromptEmbeddedSource, ProviderTurnInput};
use std::{sync::Arc, time::Duration};
use switchboard_harness_contracts::{ForkOpening, ForkReply, HarnessSessionId, RequestFuture};
use switchboard_session_payloads::side_question::{
    SideQuestionFailureReason as Failure, SideQuestionReply as Answer,
};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Eq, PartialEq, thiserror::Error)]
pub enum PromptPreparationError {
    #[error("Claude requires one selected skill in the prompt")]
    InvalidSelection,
    #[error("Claude does not support attachment media type {0}")]
    UnsupportedMediaType(String),
}

/// Both prompt preparation and direct writer offers must agree with the bridge schema.
pub(crate) fn validate_media(block: &PromptContent) -> Result<(), PromptPreparationError> {
    let unsupported = match block {
        PromptContent::Text { .. }
        | PromptContent::ResourceLink { .. }
        | PromptContent::EmbeddedResource {
            source: PromptEmbeddedSource::Text(_),
            ..
        } => return Ok(()),
        PromptContent::Image { mime_type, .. } => match mime_type.as_str() {
            "image/png" | "image/jpeg" | "image/webp" | "image/gif" => return Ok(()),
            other => other,
        },
        PromptContent::Audio { mime_type, .. } => mime_type.as_str(),
        PromptContent::EmbeddedResource {
            mime_type,
            source: PromptEmbeddedSource::Blob(_),
            ..
        } => match mime_type.as_ref().map(|mime| mime.as_str()) {
            Some("application/pdf") => return Ok(()),
            Some(other) => other,
            None => "unspecified binary",
        },
    };
    Err(PromptPreparationError::UnsupportedMediaType(
        unsupported.to_owned(),
    ))
}

pub fn prepare_prompt(input: ProviderTurnInput) -> Result<PreparedPrompt, PromptPreparationError> {
    if let ProviderTurnInput::Prompt(submission) = &input {
        submission.content.iter().try_for_each(validate_media)?;
    }
    prepare_selection(input).ok_or(PromptPreparationError::InvalidSelection)
}

fn prepare_selection(input: ProviderTurnInput) -> Option<PreparedPrompt> {
    let ProviderTurnInput::Prompt(submission) = input else {
        return Some(PreparedPrompt::Compaction {
            blocks: vec![PromptContent::text("/compact".into()).ok()?].into(),
        });
    };
    let submitted_text = submission.submitted_text();
    let mut blocks = submission.content;
    if let [skill] = submission.selected.as_slice() {
        let name = skill.invocation_name.as_str();
        if name.contains(char::is_whitespace) || name.starts_with('/') {
            return None;
        }
        let token = format!("${name}");
        let text_index = blocks
            .iter()
            .position(|b| matches!(b, PromptContent::Text { .. }))?;
        if blocks
            .iter()
            .enumerate()
            .any(|(i, b)| i != text_index && matches!(b, PromptContent::Text { .. }))
        {
            return None;
        }
        let (at, matched) = submitted_text
            .match_indices(&token)
            .filter(|(at, s)| {
                submitted_text
                    .get(..*at)
                    .and_then(|v| v.chars().next_back())
                    .is_none_or(char::is_whitespace)
                    && submitted_text
                        .get(at + s.len()..)
                        .and_then(|v| v.chars().next())
                        .is_none_or(char::is_whitespace)
            })
            .last()?;
        let prefix = submitted_text.get(..at)?;
        let command = format!("/{name}{}", submitted_text.get(at + matched.len()..)?);
        if prefix.is_empty() {
            blocks.remove(text_index);
        } else {
            *blocks.get_mut(text_index)? = PromptContent::text(prefix.into()).ok()?;
        }
        blocks.push(PromptContent::text(command).ok()?);
    } else if !submission.selected.is_empty() {
        return None;
    }
    Some(PreparedPrompt::Input {
        blocks: blocks.into(),
        submitted_text,
        selected_skills: submission.selected,
    })
}
pub type ForkHook = Box<dyn FnOnce(String) -> RequestFuture<'static, bool> + Send>;
pub struct SideQuestion {
    pub opening: ForkOpening,
    pub question: String,
    pub timeout: Duration,
    pub cancel: CancellationToken,
    pub on_forked: ForkHook,
    pub on_deleted: ForkHook,
}
#[derive(Clone)]
pub struct Controls {
    pub launch: Launch,
    pub clock: Arc<dyn RuntimeClock>,
}
impl Controls {
    async fn connect(&self) -> Result<ClaudeSdkClient, BridgeError> {
        ClaudeSdkClient::connect(&self.launch, self.clock.clone()).await
    }
    pub async fn fork(&self, opening: ForkOpening) -> ForkReply {
        let Ok(client) = self.connect().await else {
            return ForkReply::NotAsked;
        };
        let mut p = json!({"parentSessionId":opening.parent.0,"cwd":opening.setup.cwd});
        if let Some(id) = opening.cut_message_id
            && let Some(params) = p.as_object_mut()
        {
            params.insert("upToMessageId".into(), json!(id));
        }
        let reply = client.call(Method::Fork, p).await;
        client.shutdown().await;
        match reply {
            Ok(v) => v
                .get("sessionId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map_or(ForkReply::Lost, |s| {
                    ForkReply::Created(HarnessSessionId(s.into()))
                }),
            Err(
                BridgeError::Refused(_)
                | BridgeError::Unauthorized(_)
                | BridgeError::NotRestored(_)
                | BridgeError::SessionNotFound(_)
                | BridgeError::AuthenticationRequired(_)
                | BridgeError::SettingsUnavailable(_),
            ) => ForkReply::Refused,
            Err(
                BridgeError::Installation | BridgeError::NodeUnavailable | BridgeError::Unavailable,
            ) => ForkReply::NotAsked,
            Err(BridgeError::InvalidFrame | BridgeError::OutcomeUnknown(_)) => ForkReply::Lost,
        }
    }
    pub async fn delete(&self, id: String) -> bool {
        let Ok(client) = self.connect().await else {
            return false;
        };
        let result = client.call(Method::Delete, json!({"sessionId":id})).await;
        client.shutdown().await;
        result.is_ok_and(|v| v.get("deleted").and_then(Value::as_bool) == Some(true))
    }
    pub async fn ask(&self, question: SideQuestion) -> Answer {
        let failed = |reason| Answer::Failed { reason };
        let deadline = self.clock.monotonic_now().after(question.timeout);
        let Ok(Ok(mut client)) =
            router_clock::timeout_at(self.clock.as_ref(), deadline, self.connect()).await
        else {
            return failed(Failure::ProviderFailed);
        };
        let params = json!({"parentSessionId":question.opening.parent.0,"cwd":question.opening.setup.cwd,"question":question.question});
        // The caller's budget includes connection setup. Keep the interrupt and
        // custody notifications on the same deadline as the requested answer.
        let remaining = deadline.saturating_duration_since(self.clock.monotonic_now());
        let writer = client.writer.clone();
        let request = writer.call_with_timeout(Method::SideQuestion, params, remaining);
        tokio::pin!(request);
        let mut created = Some(question.on_forked);
        let mut deleted = Some(question.on_deleted);
        let mut child: Option<String> = None;
        let mut stopped = None;
        let mut interrupted = false;
        let answer = loop {
            if stopped.is_some()
                && !interrupted
                && let Some(id) = &child
            {
                interrupted = true;
                // Do not block fork cleanup on a second response from a stalled child.
                let _ = writer.submit(Method::Interrupt, json!({"sessionId":id}));
            }
            tokio::select! {
            biased;
            ()=question.cancel.cancelled(),if stopped.is_none()=>stopped=Some(Failure::Cancelled),
            ()=self.clock.sleep_until(deadline),if stopped.is_none()=>stopped=Some(Failure::TimedOut),
            notice=client.next_event()=>{
            let Some(note)=notice else{break failed(Failure::EndedUnknown)};
            let Some(id)=note.params.get("sessionId").and_then(Value::as_str).map(str::to_owned)else{break failed(Failure::EndedUnknown)};
            if note.method==Notice::ForkCreated&&let Some(hook)=created.take(){
            child=Some(id.clone());if !hook(id).await{stopped=Some(Failure::EndedUnknown);}
            }else if note.method==Notice::ForkDeleted&&child.as_ref()==Some(&id)&&let Some(hook)=deleted.take()&&!hook(id).await{
            stopped=Some(Failure::EndedUnknown);
            }
            }
            reply=&mut request=>{
            if let Some(reason)=stopped{break failed(reason)}
            if created.is_some()||deleted.is_some(){break failed(Failure::EndedUnknown)}
            if let Ok(v)=reply&&v.get("isError")==Some(&Value::Bool(false))&&let Some(text)=v.get("answer").and_then(Value::as_str){break Answer::Answered{text:text.into()}}
            break failed(Failure::ProviderFailed);
            }
            }
        };
        client.shutdown().await;
        answer
    }
}
