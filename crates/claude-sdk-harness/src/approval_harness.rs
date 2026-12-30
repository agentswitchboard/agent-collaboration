use crate::{
    client::Writer,
    locked,
    protocol::{Method, Notice, Notification},
};
use approval_request_protocol::{
    ApprovalOfferTooLarge, ChoiceOption, ChoiceOptions, Description, HolderEnding, Label, Location,
    MultiChoiceSelection, OfferedOption, OfferedOptionId, OfferedOptions, OptionEffect,
    OptionLifetime, ProposedChange, ProviderCancellation, ProviderStopCause, QuestionAnswer,
    QuestionAnswerValue, QuestionField, QuestionFieldAnswers, QuestionFieldId, QuestionFields,
    QuestionOffer, ToolInput, ToolKind, ToolRequestOffer, ToolRequestOfferFields,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex},
};
use switchboard_approval_ports::{
    ApprovalCustodyPort, ApprovalHarnessPort, ApprovalReply, ApprovalScope, ApprovalToolCallId,
    HarnessApprovalValues, MacWaitCause, ProviderAskEnding, ProviderAskOffer, ReplyHandoverKind,
    ReplyKind, ReplySubmissionKind, ReplySubmissionOutcome, StartedReplySubmission, UncarriableAsk,
    UncarriableShape, UnstartedWaitRelease, WaitBindingRevocation, WaitReleaseKind,
    WaitReleaseOutcome, WaitingRequestId,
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
fn invalid_offer() -> UncarriableAsk {
    UncarriableAsk::InvalidOffer(UncarriableShape::UnsupportedShape)
}

fn too_large(error: ApprovalOfferTooLarge) -> UncarriableAsk {
    UncarriableAsk::TooLarge {
        bytes: error.bytes,
        maximum: error.maximum,
    }
}

fn tool_request(tool: &str, input: &Value) -> Result<ProviderAskOffer, UncarriableAsk> {
    let kind = match tool {
        "Bash" => ToolKind::Execute,
        "Read" => ToolKind::Read,
        "Edit" | "Write" => ToolKind::Edit,
        "Glob" | "Grep" | "WebSearch" => ToolKind::Search,
        "WebFetch" => ToolKind::Fetch,
        _ => ToolKind::Other,
    };
    let mut locations = Vec::new();
    let mut changes = Vec::new();
    if let Some(path) = input.get("file_path").and_then(Value::as_str) {
        locations.push(Location {
            path: path.into(),
            line: None,
        });
        if kind == ToolKind::Edit {
            let text = if tool == "Write" {
                "content"
            } else {
                "new_string"
            };
            let new_text = input
                .get(text)
                .and_then(Value::as_str)
                .ok_or_else(invalid_offer)?;
            changes.push(ProposedChange {
                path: path.into(),
                old_text: input
                    .get("old_string")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                new_text: new_text.into(),
            });
        }
    }
    let mut options = Vec::new();
    for (num, name, effect) in [
        (1, "Allow once", OptionEffect::Allow),
        (2, "Deny", OptionEffect::Decline),
    ] {
        options.push(OfferedOption {
            id: OfferedOptionId::new(num).map_err(|_| invalid_offer())?,
            label: Label::new(name).map_err(|_| invalid_offer())?,
            effect,
            lasts: OptionLifetime::ThisRequest {},
        })
    }
    let offer = ToolRequestOffer::new(ToolRequestOfferFields {
        title: tool.to_owned(),
        tool: Some(tool.to_owned()),
        kind,
        input: if input.is_null() {
            ToolInput::NotReported {}
        } else {
            ToolInput::Reported {
                json: input.to_string(),
            }
        },
        changes,
        locations,
        texts: Vec::new(),
        attachments: Vec::new(),
        options: OfferedOptions::new(options).map_err(|_| invalid_offer())?,
    })
    .map_err(too_large)?;
    Ok(ProviderAskOffer::ToolRequest { offer })
}
fn question_fields(input: &Value) -> Option<QuestionFields> {
    let mut fields = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, q) in input.get("questions")?.as_array()?.iter().enumerate() {
        let field_id = QuestionFieldId::new(u8::try_from(i + 1).ok()?).ok()?;
        let prompt = q.get("question")?.as_str()?;
        if !seen.insert(prompt) {
            return None;
        }
        let label = Label::new(prompt).ok()?;
        let description = q
            .get("header")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(Description::new)
            .transpose()
            .ok()?;
        let mut choices = vec![];
        let mut labels = BTreeSet::new();
        for (j, c) in q.get("options")?.as_array()?.iter().enumerate() {
            let name = c.get("label")?.as_str()?;
            if !labels.insert(name) {
                return None;
            }
            let display = match c.get("description").and_then(Value::as_str) {
                Some(detail) if !detail.is_empty() => format!("{name} – {detail}"),
                _ => name.to_owned(),
            };
            choices.push(ChoiceOption {
                option_id: OfferedOptionId::new(u8::try_from(j + 1).ok()?).ok()?,
                label: Label::new(display).ok()?,
            });
        }
        let options = ChoiceOptions::new(choices).ok()?;
        fields.push(
            if q.get("multiSelect").and_then(Value::as_bool) == Some(true) {
                QuestionField::MultiChoice {
                    field_id,
                    label,
                    description,
                    required: true,
                    selection: MultiChoiceSelection::new(options, Some(1), None).ok()?,
                }
            } else {
                QuestionField::SingleChoice {
                    field_id,
                    label,
                    description,
                    required: true,
                    options,
                }
            },
        );
    }
    QuestionFields::new(fields).ok()
}
fn question_offer(input: &Value) -> Result<ProviderAskOffer, UncarriableAsk> {
    let offer = QuestionOffer::new(
        Description::new("Claude asks").map_err(|_| invalid_offer())?,
        question_fields(input).ok_or_else(invalid_offer)?,
    )
    .map_err(too_large)?;
    Ok(ProviderAskOffer::ProviderQuestion { offer })
}

// The displayed choices include descriptions. Claude expects the original labels.
fn answered_input(mut input: Value, fields: &QuestionFieldAnswers) -> Option<Value> {
    let mut answers = serde_json::Map::new();
    let questions = input.get("questions")?.as_array()?;
    if fields.len() != questions.len() {
        return None;
    }
    for field in fields.iter() {
        let q = questions.get(usize::from(field.field_id.get()).checked_sub(1)?)?;
        let QuestionAnswerValue::SelectedOptions {
            selected_option_ids,
        } = &field.value
        else {
            return None;
        };
        if selected_option_ids.is_empty()
            || selected_option_ids.len() > 1
                && q.get("multiSelect").and_then(Value::as_bool) != Some(true)
        {
            return None;
        }
        let mut seen = BTreeSet::new();
        let labels = selected_option_ids
            .iter()
            .map(|id| {
                if !seen.insert(id) {
                    return None;
                }
                q.get("options")?
                    .get(usize::from(id.get()).checked_sub(1)?)?
                    .get("label")?
                    .as_str()
            })
            .collect::<Option<Vec<_>>>()?;
        answers.insert(
            q.get("question")?.as_str()?.into(),
            Value::String(labels.join(", ")),
        );
    }
    if answers.len() != questions.len() {
        return None;
    }
    input
        .as_object_mut()?
        .insert("answers".into(), Value::Object(answers));
    Some(input)
}
fn decided_answer<T>(ending: HolderEnding<T, ProviderCancellation>) -> Result<T, String> {
    match ending {
        HolderEnding::Decided { answer, .. } => Ok(answer),
        HolderEnding::TimedOut {} => Err("Approval request timed out".into()),
        HolderEnding::Cancelled { reason } => {
            let cause = match reason {
                ProviderCancellation::SessionEnded {} => "the session ended",
                ProviderCancellation::EnrollmentEnded {} => "enrollment ended",
                ProviderCancellation::RequesterGone {} => "the requester left",
                ProviderCancellation::Stopped { cause } => match cause {
                    ProviderStopCause::TurnStopped => "the turn stopped",
                    ProviderStopCause::AskReplaced => "the request was replaced",
                    ProviderStopCause::AskWithdrawn => "the request was withdrawn",
                    ProviderStopCause::SessionClosed => "the session closed",
                    ProviderStopCause::ProviderConnectionLost => "the provider disconnected",
                    ProviderStopCause::HolderRefusedLocally => "the holder refused locally",
                },
            };
            Err(format!("Request cancelled because {cause}"))
        }
    }
}
fn decision(wait: &Wait, reply: ApprovalReply) -> Result<Value, String> {
    let updated = match reply.into_kind() {
        ReplyKind::LocalRefusal(reason) => return Err(format!("Local approval refusal: {reason}")),
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval { ending })
            if !wait.question =>
        {
            match decided_answer(ending)?.get() {
                1 if wait.input.is_null() => return Ok(json!({"behavior":"allow"})),
                1 => wait.input.clone(),
                2 => return Err("Permission denied by the approver".into()),
                _ => return Err("Invalid approval option".into()),
            }
        }
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion { ending })
            if wait.question =>
        {
            match decided_answer(ending)? {
                QuestionAnswer::Declined {} => {
                    return Err("The approver declined to answer the question".into());
                }
                QuestionAnswer::Answered { fields } => answered_input(wait.input.clone(), &fields)
                    .ok_or("Invalid or incomplete question answer")?,
            }
        }
        ReplyKind::CentralEnding(_) => return Err("Answer does not match the request".into()),
    };
    Ok(json!({"behavior":"allow","updatedInput":updated}))
}
fn denied(message: String) -> Value {
    json!({"behavior":"deny","message":message})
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
            return submit(
                writer,
                request,
                denied(UncarriableAsk::UnprovedTurn.to_string()),
            );
        };
        if !is_question && injected_router_tool(data, &self.router_tools) {
            return submit(
                writer,
                request,
                json!({"behavior":"allow","updatedInput":input}),
            );
        }
        let offer = if is_question {
            question_offer(input)
        } else {
            tool_request(tool, input)
        };
        let offer = match offer {
            Ok(offer) => offer,
            Err(UncarriableAsk::TooLarge { bytes, maximum }) => {
                return submit(
                    writer,
                    request,
                    denied(format!(
                        "Approval request too large ({bytes} bytes exceeds maximum {maximum} bytes)"
                    )),
                );
            }
            Err(reason) => return submit(writer, request, denied(reason.to_string())),
        };
        let (Some(call), Ok(nonce)) = (
            data["toolUseID"]
                .as_str()
                .and_then(ApprovalToolCallId::from_agent),
            Uuid::now_v7().to_string().parse(),
        ) else {
            return submit(
                writer,
                request,
                denied(UncarriableAsk::UnprovedTool.to_string()),
            );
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
