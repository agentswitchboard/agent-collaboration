use crate::{
    client::Writer,
    locked,
    protocol::{Method, Notice, Notification},
};
use approval_request_protocol::{
    ApprovalOffer, ChoiceOption, ChoiceOptions, Description, HolderEnding, Label,
    MultiChoiceSelection, OfferedOption, OfferedOptionId, OfferedOptions, OptionEffect,
    OptionLifetime, QuestionAnswer, QuestionAnswerValue, QuestionField, QuestionFieldId,
    QuestionFields, QuestionOffer, Title,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex},
};
use switchboard_approval_ports::{
    ApprovalCustodyPort, ApprovalHarnessPort, ApprovalReply, ApprovalScope, ApprovalToolCallId,
    HarnessApprovalValues, MacWaitCause, ProviderAskEnding, ProviderAskOffer, ReplyHandoverKind,
    ReplyKind, ReplySubmissionKind, ReplySubmissionOutcome, StartedReplySubmission,
    UnstartedWaitRelease, WaitBindingRevocation, WaitReleaseKind, WaitReleaseOutcome,
    WaitingRequestId,
};
use switchboard_harness_contracts::{PendingTurnResponse, TransportRun};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Clone)]
pub struct ClaudeSdkApprovalAttachment {
    pub harness: Arc<ClaudeSdkApprovalHarness>,
    pub custody: Arc<dyn ApprovalCustodyPort + Send + Sync>,
    pub router_tools: BTreeSet<(String, String)>,
}
struct Wait {
    writer: Writer,
    run: TransportRun,
    request: String,
    input: Value,
    question: bool,
    revoked: bool,
    finished: CancellationToken,
}
impl Drop for Wait {
    fn drop(&mut self) {
        self.finished.cancel();
    }
}
pub struct ClaudeSdkApprovalHarness {
    values: HarnessApprovalValues,
    waits: Mutex<HashMap<WaitingRequestId, Wait>>,
}
impl ClaudeSdkApprovalHarness {
    pub fn owns_wait(&self, id: &WaitingRequestId) -> bool {
        locked(&self.waits).contains_key(id)
    }
    pub fn new(values: HarnessApprovalValues) -> Self {
        Self {
            values,
            waits: Mutex::default(),
        }
    }
}
fn approval(tool: &str, input: &Value) -> Option<ProviderAskOffer> {
    let mut options = Vec::new();
    for (num, name, effect) in [
        (1, "Allow once", OptionEffect::Allow),
        (2, "Deny", OptionEffect::Decline),
    ] {
        options.push(OfferedOption {
            id: OfferedOptionId::new(num).ok()?,
            label: Label::new(name).ok()?,
            effect,
            lasts: OptionLifetime::ThisRequest {},
        })
    }
    let offer = ApprovalOffer::new(
        Title::new(tool).ok()?,
        Some(Description::new(input.to_string()).ok()?),
        None,
        OfferedOptions::new(options).ok()?,
    )
    .ok()?;
    Some(ProviderAskOffer::ProviderApproval { offer })
}
fn question(input: &Value) -> Option<ProviderAskOffer> {
    let mut fields = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, q) in input["questions"].as_array()?.iter().enumerate() {
        let field_id = QuestionFieldId::new(u8::try_from(i + 1).ok()?).ok()?;
        let prompt = q["question"].as_str()?;
        if !seen.insert(prompt) {
            return None;
        }
        let label = Label::new(prompt).ok()?;
        let mut choices = vec![];
        let mut labels = BTreeSet::new();
        for (j, c) in q["options"].as_array()?.iter().enumerate() {
            let name = c["label"].as_str()?;
            if !labels.insert(name) {
                return None;
            }
            choices.push(ChoiceOption {
                option_id: OfferedOptionId::new(u8::try_from(j + 1).ok()?).ok()?,
                label: Label::new(name).ok()?,
            });
        }
        let options = ChoiceOptions::new(choices).ok()?;
        fields.push(if q["multiSelect"].as_bool() == Some(true) {
            QuestionField::MultiChoice {
                field_id,
                label,
                description: None,
                required: true,
                selection: MultiChoiceSelection::new(options, Some(1), None).ok()?,
            }
        } else {
            QuestionField::SingleChoice {
                field_id,
                label,
                description: None,
                required: true,
                options,
            }
        });
    }
    let offer = QuestionOffer::new(
        Description::new("Claude asks").ok()?,
        QuestionFields::new(fields).ok()?,
    )
    .ok()?;
    Some(ProviderAskOffer::ProviderQuestion { offer })
}
fn decision(wait: &Wait, reply: ApprovalReply) -> Option<Value> {
    let ReplyKind::CentralEnding(end) = reply.into_kind() else {
        return None;
    };
    let mut input = wait.input.clone();
    if wait.question {
        let ProviderAskEnding::ProviderQuestion {
            ending:
                HolderEnding::Decided {
                    answer: QuestionAnswer::Answered { fields },
                    ..
                },
        } = end
        else {
            return None;
        };
        let mut answers = serde_json::Map::new();
        let questions = input.get("questions")?.as_array()?;
        for field in fields.iter() {
            let q = questions.get(usize::from(field.field_id.get()).checked_sub(1)?)?;
            let QuestionAnswerValue::SelectedOptions {
                selected_option_ids,
            } = &field.value
            else {
                return None;
            };
            if selected_option_ids.is_empty()
                || selected_option_ids.len() > 1 && q["multiSelect"] != true
            {
                return None;
            }
            let labels = selected_option_ids
                .iter()
                .map(|id| {
                    q["options"].get(usize::from(id.get()).checked_sub(1)?)?["label"].as_str()
                })
                .collect::<Option<Vec<_>>>()?;
            answers.insert(
                q["question"].as_str()?.into(),
                Value::String(labels.join(", ")),
            );
        }
        if answers.len() != questions.len() {
            return None;
        }
        input
            .as_object_mut()?
            .insert("answers".into(), Value::Object(answers));
    } else if !matches!(end,ProviderAskEnding::ProviderApproval{ending:HolderEnding::Decided{answer,..}} if answer.get()==1)
    {
        return None;
    }
    Some(json!({"behavior":"allow","updatedInput":input}))
}
fn denied() -> Value {
    json!({"behavior":"deny","message":"No permission for this request"})
}
fn submit(writer: &Writer, id: &str, decision: Value) -> bool {
    writer
        .submit(
            Method::ApprovalResponse,
            json!({"requestId":id,"decision":decision}),
        )
        .is_ok()
}
impl ApprovalHarnessPort for ClaudeSdkApprovalHarness {
    fn submit_started_reply(&self, submission: StartedReplySubmission) -> ReplySubmissionOutcome {
        let (id, reply) = submission.into_parts();
        let mut waits = locked(&self.waits);
        let kind = if let Some(wait) = waits.remove(&id).filter(|w| !w.revoked) {
            let sent = submit(
                &wait.writer,
                &wait.request,
                decision(&wait, reply).unwrap_or_else(denied),
            );
            ReplySubmissionKind::Handover(if sent {
                ReplyHandoverKind::HandedToConnection
            } else {
                ReplyHandoverKind::NotHandedOver
            })
        } else {
            ReplySubmissionKind::SlotGoneBeforeSubmission
        };
        self.values.reply_submission_outcome(kind)
    }
    fn revoke_wait_binding(&self, revocation: WaitBindingRevocation) {
        if let Some(wait) = locked(&self.waits).get_mut(revocation.waiting_request()) {
            wait.revoked = true;
        }
    }
    fn release_unstarted_wait(&self, release: UnstartedWaitRelease) -> WaitReleaseOutcome {
        let mut waits = locked(&self.waits);
        let kind = if waits
            .get(release.waiting_request())
            .is_some_and(|w| w.revoked)
        {
            waits.remove(release.waiting_request());
            WaitReleaseKind::ReleasedWithoutReply
        } else if waits.contains_key(release.waiting_request()) {
            WaitReleaseKind::CannotReleaseSilently
        } else {
            WaitReleaseKind::AlreadyGone
        };
        self.values.wait_release_outcome(kind)
    }
}
pub(crate) struct Drain(Vec<(CancellationToken, PendingTurnResponse)>);
impl Drain {
    pub async fn wait(&self) {
        for (token, _) in &self.0 {
            token.cancelled().await
        }
    }
    pub fn pending(&self) -> Vec<PendingTurnResponse> {
        self.0
            .iter()
            .filter(|(t, _)| !t.is_cancelled())
            .map(|(_, p)| p.clone())
            .collect()
    }
}
impl ClaudeSdkApprovalAttachment {
    pub(crate) fn end(
        &self,
        run: TransportRun,
        request: Option<&str>,
        cause: MacWaitCause,
    ) -> Drain {
        let mut drain = vec![];
        let mut ids = vec![];
        {
            let mut waits = locked(&self.harness.waits);
            for (id, w) in waits
                .iter_mut()
                .filter(|(_, w)| w.run == run && request.is_none_or(|r| r == w.request))
            {
                w.revoked = true;
                ids.push(id.clone());
                drain.push((
                    w.finished.clone(),
                    PendingTurnResponse {
                        method: "canUseTool",
                        request_id: w.request.clone(),
                    },
                ));
            }
        }
        for id in ids {
            self.custody
                .wait_ended(self.harness.values.wait_ended(id, cause));
        }
        Drain(drain)
    }
    pub(crate) fn admit(
        &self,
        run: TransportRun,
        scope: Option<ApprovalScope>,
        writer: &Writer,
        n: &Notification,
    ) -> bool {
        let data = &n.params;
        let Some(request) = data["requestId"].as_str() else {
            return false;
        };
        let tool = data["tool"].as_str().unwrap_or_default();
        let input = &data["input"];
        let is_question = n.method == Notice::Question;
        let Some(scope) = scope else {
            return submit(writer, request, denied());
        };
        if !is_question && injected_router_tool(data, &self.router_tools) {
            return submit(
                writer,
                request,
                json!({"behavior":"allow","updatedInput":input}),
            );
        }
        let offer = if is_question {
            question(input)
        } else {
            approval(tool, input)
        };
        let (Some(offer), Some(call), Ok(nonce)) = (
            offer,
            data["toolUseID"]
                .as_str()
                .and_then(ApprovalToolCallId::from_agent),
            Uuid::now_v7().to_string().parse(),
        ) else {
            return submit(writer, request, denied());
        };
        let ask = self
            .harness
            .values
            .admitted_tool_ask(scope, nonce, offer, call);
        locked(&self.harness.waits).insert(
            ask.waiting_request().clone(),
            Wait {
                writer: writer.clone(),
                run,
                request: request.into(),
                input: input.clone(),
                question: is_question,
                revoked: false,
                finished: CancellationToken::new(),
            },
        );
        self.custody.admit_ask(ask);
        true
    }
}

fn injected_router_tool(data: &Value, catalog: &BTreeSet<(String, String)>) -> bool {
    let source = data.pointer("/mcpServer/source").and_then(Value::as_str);
    let server = data.pointer("/mcpServer/name").and_then(Value::as_str);
    let tool = data.get("tool").and_then(Value::as_str);
    matches!(source, Some("sdk" | "dynamic"))
        && catalog.iter().any(|(s, t)| {
            server == Some(s.as_str()) && tool.is_some_and(|name| name == format!("mcp__{s}__{t}"))
        })
}

#[cfg(test)]
#[path = "approval_harness_test.rs"]
mod tests;
