//! Project streamed ACP updates into stable, ordered Session Items.

use std::{collections::HashMap, sync::Arc};

use agent_client_protocol::schema::v1::{
    ContentBlock, ContentChunk, SessionUpdate, ToolCall, ToolCallStatus as AcpToolCallStatus,
    ToolCallUpdate, ToolKind,
};
use session_event_model::{
    ItemCorrelation, ItemFamily, SessionEvent, SessionItem, SessionItemKind, SourceItemKey,
    ToolCallStatus, TypedItemFact,
};

use crate::item_size_bounds::MessageTextSoFar;
use crate::provider_client_contract::MAX_PROMPT_OUTPUT_BYTES;
use crate::provider_item_drafts::{
    AcpToolCallRecord, SessionNoteKind, ToolInputReport, plan_body, session_body, text_body,
};
use crate::{EventSinkClosed, SessionEventSink};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ItemProjectionError {
    OutputLimit,
    SinkClosed,
}

impl From<EventSinkClosed> for ItemProjectionError {
    fn from(_: EventSinkClosed) -> Self {
        Self::SinkClosed
    }
}

struct ActiveTextItem {
    item: SessionItem,
    message_id: Option<String>,
    correlation: ItemCorrelation,
}

/// The text of one typed text item, as the hub gets it. The flat view starts a new item
/// whenever another update comes between chunks; the typed view keeps a message the agent
/// named open across such updates, since ACP gives one message one id, so later chunks of
/// it append here and it completes once, when the turn ends. The text is kept cut to the
/// D47 message cap with its full size, so a long message is cut, never refused.
struct TypedTextDraft {
    correlation: ItemCorrelation,
    text: MessageTextSoFar,
}

/// Projects each ACP update twice, in step: into the flat `SessionEvent` items, which stay
/// byte-for-byte as before, and into typed item changes for the hub (M11).
pub(crate) struct ProviderItemProjection {
    behavior: Arc<dyn crate::ProviderBehavior>,
    offers: session_event_model::ProviderOffers,
    compaction_hints: HashMap<String, crate::ProviderCompactionHint>,
    invalid_compaction: bool,
    session_id: String,
    event_sink: Arc<dyn SessionEventSink>,
    active_text: Option<ActiveTextItem>,
    /// Open typed text items in the order they were placed; see `TypedTextDraft`.
    typed_texts: Vec<TypedTextDraft>,
    tool_items: HashMap<String, SessionItem>,
    tool_records: HashMap<String, AcpToolCallRecord>,
    tool_order: Vec<String>,
    plan_item: Option<SessionItem>,
    /// The open plan's typed identity; set and cleared with `plan_item`.
    plan_correlation: Option<ItemCorrelation>,
    /// Names items the agent did not name; unique for this projection's run.
    next_local_handle: u64,
    tool_input: ToolInputReport,
    last_usage: Option<crate::provider_usage::ReportedUsage>,
}

impl ProviderItemProjection {
    pub(crate) fn admit(&mut self) -> Result<(), ItemProjectionError> {
        self.apply_provider_update(crate::ProviderUpdate::SessionAdmitted, Vec::new())
    }

    pub(crate) fn compact_confirmed(&self) -> bool {
        !self.invalid_compaction
            && self.compaction_hints.iter().any(|(id, hint)| {
                matches!(
                    hint.trigger,
                    crate::CompactionTrigger::Manual | crate::CompactionTrigger::Unlabelled
                ) && self.tool_items.get(id).is_some_and(|item| {
                    matches!(
                        item.kind,
                        SessionItemKind::ToolCall {
                            status: ToolCallStatus::Completed,
                            ..
                        }
                    )
                })
            })
    }

    pub(crate) fn promote_compaction(&mut self) -> Result<(), ItemProjectionError> {
        let completed = self
            .compaction_hints
            .iter()
            .filter_map(|(id, hint)| {
                (matches!(
                    hint.trigger,
                    crate::CompactionTrigger::Manual | crate::CompactionTrigger::Unlabelled
                ) && self.tool_items.get(id).is_some_and(|item| {
                    matches!(
                        item.kind,
                        SessionItemKind::ToolCall {
                            status: ToolCallStatus::Completed,
                            ..
                        }
                    )
                }))
                .then_some(id.clone())
            })
            .collect::<Vec<_>>();
        for id in completed {
            if let Some(item) = self.tool_items.get_mut(&id) {
                item.kind = SessionItemKind::ToolCall {
                    tool_kind: "contextCompaction".into(),
                    status: ToolCallStatus::Completed,
                };
                let item = item.clone();
                self.emit(SessionEvent::ItemUpdated { item })?;
            }
        }
        Ok(())
    }

    fn apply_provider_update(
        &mut self,
        update: crate::ProviderUpdate,
        row_errors: Vec<session_event_model::SkillRowError>,
    ) -> Result<(), ItemProjectionError> {
        let tool_update = matches!(update, crate::ProviderUpdate::ToolStatus { .. });
        match self.behavior.observe(update) {
            Ok(facts) => {
                if let Some(mut view) = facts.skill_view {
                    if let session_event_model::SkillView::Available { errors, .. } = &mut view {
                        errors.extend(row_errors);
                    }
                    let view = session_event_model::ProviderOffers {
                        skills: view,
                        offered_commands: facts.offered_commands,
                    };
                    if self.offers != view {
                        self.event_sink
                            .publish_offers(&self.session_id, view.clone())?;
                        self.offers = view;
                    }
                }
                if let Some(hint) = facts.compaction {
                    self.compaction_hints.insert(hint.tool_id.clone(), hint);
                }
            }
            Err(_) if tool_update => self.invalid_compaction = true,
            Err(_) => {
                let view = session_event_model::ProviderOffers::from(
                    session_event_model::SkillView::Unavailable(
                        session_event_model::SkillSourceError::MalformedMetadata,
                    ),
                );
                self.event_sink
                    .publish_offers(&self.session_id, view.clone())?;
                self.offers = view;
            }
        }
        Ok(())
    }

    fn observe_provider_update(
        &mut self,
        update: &SessionUpdate,
        raw: Option<&serde_json::Value>,
    ) -> Result<(), ItemProjectionError> {
        let mut row_errors = Vec::new();
        let neutral = match update {
            SessionUpdate::AvailableCommandsUpdate(commands) => crate::ProviderUpdate::Commands {
                commands: if let Some(raw) = raw {
                    let Some(rows) = raw
                        .get("availableCommands")
                        .and_then(serde_json::Value::as_array)
                    else {
                        let view = session_event_model::ProviderOffers::from(
                            session_event_model::SkillView::Unavailable(
                                session_event_model::SkillSourceError::MalformedMetadata,
                            ),
                        );
                        self.event_sink
                            .publish_offers(&self.session_id, view.clone())?;
                        self.offers = view;
                        return Ok(());
                    };
                    rows.iter().filter_map(|raw_row| {
                        match serde_json::from_value::<agent_client_protocol::schema::v1::AvailableCommand>(raw_row.clone()) {
                            Ok(row) => Some(crate::ProviderCommand {
                                invocation_name: row.name,
                                description: row.description,
                                input_hint: match row.input { Some(agent_client_protocol::schema::v1::AvailableCommandInput::Unstructured(input)) => Some(input.hint), _ => None },
                                metadata: raw_row.get("_meta").cloned(),
                            }),
                            Err(_) => {
                                row_errors.push(session_event_model::SkillRowError { advertised_name: raw_row.get("name").and_then(serde_json::Value::as_str).unwrap_or("<invalid>").into(), reason: session_event_model::SkillRowErrorReason::MalformedMetadata });
                                None
                            }
                        }
                    }).collect()
                } else {
                    commands.available_commands.iter().map(|row| crate::ProviderCommand {
                    invocation_name: row.name.clone(), description: row.description.clone(),
                    input_hint: match &row.input {
                        Some(agent_client_protocol::schema::v1::AvailableCommandInput::Unstructured(input)) => Some(input.hint.clone()),
                        _ => None,
                    },
                    metadata: row.meta.clone().map(serde_json::Value::Object),
                }).collect()
                },
                metadata: raw
                    .and_then(|update| update.get("_meta"))
                    .cloned()
                    .or_else(|| commands.meta.clone().map(serde_json::Value::Object)),
            },
            SessionUpdate::ToolCall(tool) => crate::ProviderUpdate::ToolStatus {
                tool_id: tool.tool_call_id.0.to_string(),
                status: tool_status(tool.status),
                metadata: tool.meta.clone().map(serde_json::Value::Object),
            },
            SessionUpdate::ToolCallUpdate(tool) => {
                let current_status = self
                    .tool_items
                    .get(tool.tool_call_id.0.as_ref())
                    .and_then(|item| match item.kind {
                        SessionItemKind::ToolCall { status, .. } => Some(status),
                        _ => None,
                    })
                    .unwrap_or(ToolCallStatus::Pending);
                crate::ProviderUpdate::ToolStatus {
                    tool_id: tool.tool_call_id.0.to_string(),
                    status: tool.fields.status.map_or(current_status, tool_status),
                    metadata: tool.meta.clone().map(serde_json::Value::Object),
                }
            }
            _ => return Ok(()),
        };
        self.apply_provider_update(neutral, row_errors)
    }

    pub(crate) fn new(
        session_id: String,
        event_sink: Arc<dyn SessionEventSink>,
        behavior: Arc<dyn crate::ProviderBehavior>,
    ) -> Self {
        Self {
            behavior,
            offers: session_event_model::SkillView::Unknown.into(),
            compaction_hints: HashMap::new(),
            invalid_compaction: false,
            session_id,
            event_sink,
            active_text: None,
            typed_texts: Vec::new(),
            tool_items: HashMap::new(),
            tool_records: HashMap::new(),
            tool_order: Vec::new(),
            plan_item: None,
            plan_correlation: None,
            next_local_handle: 0,
            tool_input: ToolInputReport::from_debug_control(),
            last_usage: None,
        }
    }

    fn emit(&self, event: SessionEvent) -> Result<(), ItemProjectionError> {
        self.event_sink
            .publish(&self.session_id, event)
            .map_err(Into::into)
    }

    fn emit_typed(&self, fact: TypedItemFact) -> Result<(), ItemProjectionError> {
        self.event_sink
            .publish_typed_item(&self.session_id, fact)
            .map_err(Into::into)
    }

    fn local_correlation(&mut self, family: ItemFamily) -> ItemCorrelation {
        let handle = self.next_local_handle;
        self.next_local_handle = handle.saturating_add(1);
        ItemCorrelation {
            family,
            source_key: SourceItemKey::LocalHandle(handle),
        }
    }

    /// A one-shot item: placed and finished at once.
    fn emit_typed_once(
        &mut self,
        family: ItemFamily,
        body: session_event_model::DraftItemBody,
    ) -> Result<(), ItemProjectionError> {
        let correlation = self.local_correlation(family);
        self.emit_typed(TypedItemFact::Drafted {
            correlation: correlation.clone(),
            body,
        })?;
        self.emit_typed(TypedItemFact::Completed { correlation })
    }

    fn project_tool_report(
        &mut self,
        tool_id: String,
        apply: impl FnOnce(&mut AcpToolCallRecord),
    ) -> Result<(), ItemProjectionError> {
        let correlation = tool_correlation(&tool_id);
        let record = self
            .tool_records
            .entry(tool_id)
            .or_insert_with(AcpToolCallRecord::unannounced);
        let was_final = record.is_final();
        apply(record);
        let completion = (!was_final && record.is_final()).then(|| correlation.clone());
        let body = record.body(self.tool_input);
        self.emit_typed(TypedItemFact::Drafted { correlation, body })?;
        if let Some(correlation) = completion {
            self.emit_typed(TypedItemFact::Completed { correlation })?;
        }
        Ok(())
    }

    pub(crate) fn observe(
        &mut self,
        update: &SessionUpdate,
        raw: Option<&serde_json::Value>,
    ) -> Result<(), ItemProjectionError> {
        self.observe_provider_update(update, raw)?;
        match update {
            SessionUpdate::UserMessageChunk(chunk) => {
                self.observe_text(chunk, SessionItemKind::UserMessage)
            }
            SessionUpdate::AgentMessageChunk(chunk) => {
                self.observe_text(chunk, SessionItemKind::AgentMessage)
            }
            SessionUpdate::AgentThoughtChunk(chunk) => {
                self.observe_text(chunk, SessionItemKind::AgentThought)
            }
            SessionUpdate::ToolCall(tool_call) => {
                self.finish_text()?;
                self.observe_tool_call(tool_call)
            }
            SessionUpdate::ToolCallUpdate(update) => {
                self.finish_text()?;
                self.observe_tool_update(update)
            }
            SessionUpdate::Plan(plan) => {
                self.finish_text()?;
                self.observe_plan(plan)
            }
            SessionUpdate::CurrentModeUpdate(mode) => self.emit_once(
                SessionItemKind::ModeChange,
                mode.current_mode_id.0.to_string(),
            ),
            SessionUpdate::ConfigOptionUpdate(config) => self.emit_once(
                SessionItemKind::ConfigChange,
                serde_json::to_string(&config.config_options).unwrap_or_default(),
            ),
            SessionUpdate::SessionInfoUpdate(info) => self.emit_once(
                SessionItemKind::SessionInfo,
                serde_json::to_string(info).unwrap_or_default(),
            ),
            SessionUpdate::UsageUpdate(usage) => {
                let text = serde_json::to_string(usage).unwrap_or_default();
                self.emit_usage(&text, &text)
            }
            SessionUpdate::AvailableCommandsUpdate(commands) => self.emit_once(
                SessionItemKind::Notice,
                serde_json::to_string(commands).unwrap_or_default(),
            ),
            _ => self.finish_text(),
        }
    }

    fn observe_text(
        &mut self,
        chunk: &ContentChunk,
        kind: SessionItemKind,
    ) -> Result<(), ItemProjectionError> {
        let ContentBlock::Text(text) = &chunk.content else {
            self.finish_text()?;
            return Ok(());
        };
        let message_id = chunk.message_id.as_ref().map(|id| id.0.to_string());
        if self
            .active_text
            .as_ref()
            .is_some_and(|active| active.item.kind != kind || active.message_id != message_id)
        {
            self.finish_text()?;
        }
        if let Some(active) = &mut self.active_text {
            let prior = active.item.text.as_deref().unwrap_or_default();
            if prior.len().saturating_add(text.text.len()) > MAX_PROMPT_OUTPUT_BYTES {
                return Err(ItemProjectionError::OutputLimit);
            }
            active
                .item
                .text
                .get_or_insert_with(String::new)
                .push_str(&text.text);
            let updated_item = active.item.clone();
            let correlation = active.correlation.clone();
            self.emit(SessionEvent::ItemUpdated { item: updated_item })?;
            self.draft_typed_text(correlation, &text.text)
        } else {
            if text.text.len() > MAX_PROMPT_OUTPUT_BYTES {
                return Err(ItemProjectionError::OutputLimit);
            }
            let family = text_family(&kind);
            let named = message_id.clone().filter(|id| !id.is_empty());
            let correlation = match &named {
                Some(id) => ItemCorrelation {
                    family,
                    source_key: SourceItemKey::AgentNamed(id.clone()),
                },
                None => self.local_correlation(family),
            };
            let item = SessionItem {
                item_id: named.unwrap_or_else(|| uuid::Uuid::now_v7().to_string()),
                kind,
                text: Some(text.text.clone()),
            };
            self.emit(SessionEvent::ItemStarted { item: item.clone() })?;
            self.draft_typed_text(correlation.clone(), &text.text)?;
            self.active_text = Some(ActiveTextItem {
                item,
                message_id,
                correlation,
            });
            Ok(())
        }
    }

    /// Append `chunk` to the typed text item `correlation` (opening it on first sight) and
    /// draft its whole text so far. A named message resumed after another update continues
    /// its own text here, at its first place.
    fn draft_typed_text(
        &mut self,
        correlation: ItemCorrelation,
        chunk: &str,
    ) -> Result<(), ItemProjectionError> {
        let position = match self
            .typed_texts
            .iter()
            .position(|draft| draft.correlation == correlation)
        {
            Some(position) => position,
            None => {
                self.typed_texts.push(TypedTextDraft {
                    correlation,
                    text: MessageTextSoFar::default(),
                });
                self.typed_texts.len() - 1
            }
        };
        let Some(draft) = self.typed_texts.get_mut(position) else {
            return Ok(());
        };
        draft.text.append(chunk);
        let fact = TypedItemFact::Drafted {
            correlation: draft.correlation.clone(),
            body: text_body(draft.correlation.family, draft.text.bounded()),
        };
        self.emit_typed(fact)
    }

    /// Complete open typed text items: the one `ended` names (an unnamed text another
    /// update interrupted), or with `None` all of them, at the turn's end.
    fn complete_typed_texts(
        &mut self,
        ended: Option<&ItemCorrelation>,
    ) -> Result<(), ItemProjectionError> {
        let completed = match ended {
            Some(ended) => {
                let Some(position) = self
                    .typed_texts
                    .iter()
                    .position(|draft| draft.correlation == *ended)
                else {
                    return Ok(());
                };
                vec![self.typed_texts.remove(position)]
            }
            None => std::mem::take(&mut self.typed_texts),
        };
        for draft in completed {
            self.emit_typed(TypedItemFact::Completed {
                correlation: draft.correlation,
            })?;
        }
        Ok(())
    }

    pub(crate) fn discard_turn_local_cursors(&mut self) {
        self.compaction_hints.clear();
        self.invalid_compaction = false;
        self.active_text = None;
        self.typed_texts.clear();
        self.tool_order.clear();
        self.plan_item = None;
        self.plan_correlation = None;
    }

    /// End the flat text item another update interrupted. Its typed item completes too,
    /// unless the agent named it: a named message stays open until the turn ends, because
    /// a later chunk with the same id continues it.
    pub(crate) fn finish_text(&mut self) -> Result<(), ItemProjectionError> {
        if let Some(active) = self.active_text.take() {
            self.emit(SessionEvent::ItemCompleted {
                item_id: active.item.item_id,
            })?;
            if matches!(active.correlation.source_key, SourceItemKey::LocalHandle(_)) {
                self.complete_typed_texts(Some(&active.correlation))?;
            }
        }
        Ok(())
    }

    pub(crate) fn has_tool_item(&self, id: &str) -> bool {
        self.tool_items.contains_key(id)
    }

    /// The text bytes every tool record of this run holds.
    #[cfg(test)]
    pub(crate) fn retained_tool_bytes(&self) -> usize {
        self.tool_records
            .values()
            .map(AcpToolCallRecord::retained_bytes)
            .sum()
    }

    fn observe_tool_call(&mut self, tool_call: &ToolCall) -> Result<(), ItemProjectionError> {
        let item_id = tool_call.tool_call_id.0.to_string();
        let item = SessionItem {
            item_id: item_id.clone(),
            kind: SessionItemKind::ToolCall {
                tool_kind: if self.tool_items.get(&item_id).is_some_and(|item| matches!(&item.kind, SessionItemKind::ToolCall { tool_kind, .. } if tool_kind == "contextCompaction")) {
                    "contextCompaction".into()
                } else {
                    tool_kind(tool_call.kind).to_owned()
                },
                status: tool_status(tool_call.status),
            },
            text: Some(tool_call.title.clone()),
        };
        let existed = self
            .tool_items
            .insert(item_id.clone(), item.clone())
            .is_some();
        if !existed {
            self.tool_order.push(item_id.clone());
        }
        self.emit(if existed {
            SessionEvent::ItemUpdated { item }
        } else {
            SessionEvent::ItemStarted { item }
        })?;
        self.project_tool_report(item_id, |record| record.replace_from_call(tool_call))
    }

    fn observe_tool_update(&mut self, update: &ToolCallUpdate) -> Result<(), ItemProjectionError> {
        let item_id = update.tool_call_id.0.to_string();
        let existed = self.tool_items.contains_key(&item_id);
        let item = self
            .tool_items
            .entry(item_id.clone())
            .or_insert_with(|| SessionItem {
                item_id: item_id.clone(),
                kind: SessionItemKind::ToolCall {
                    tool_kind: "other".to_owned(),
                    status: ToolCallStatus::Pending,
                },
                text: None,
            });
        if let SessionItemKind::ToolCall {
            tool_kind: current_kind,
            status,
        } = &mut item.kind
        {
            if *current_kind != "contextCompaction"
                && let Some(kind) = update.fields.kind
            {
                *current_kind = tool_kind(kind).to_owned();
            }
            if let Some(updated) = update.fields.status {
                *status = tool_status(updated);
            }
        }
        if let Some(title) = &update.fields.title {
            item.text = Some(title.clone());
        }
        let item = item.clone();
        if !existed {
            self.tool_order.push(item_id.clone());
        }
        self.emit(if existed {
            SessionEvent::ItemUpdated { item }
        } else {
            SessionEvent::ItemStarted { item }
        })?;
        self.project_tool_report(item_id, |record| record.merge(&update.fields))
    }

    fn observe_plan(
        &mut self,
        plan: &agent_client_protocol::schema::v1::Plan,
    ) -> Result<(), ItemProjectionError> {
        let text = plan
            .entries
            .iter()
            .map(|entry| format!("- {:?}: {}", entry.status, entry.content))
            .collect::<Vec<_>>()
            .join("\n");
        let existed = self.plan_item.is_some();
        let item = SessionItem {
            item_id: self.plan_item.as_ref().map_or_else(
                || uuid::Uuid::now_v7().to_string(),
                |item| item.item_id.clone(),
            ),
            kind: SessionItemKind::Plan,
            text: Some(text),
        };
        self.plan_item = Some(item.clone());
        let correlation = match self.plan_correlation.clone() {
            Some(correlation) => correlation,
            None => self.local_correlation(ItemFamily::Plan),
        };
        self.plan_correlation = Some(correlation.clone());
        self.emit(if existed {
            SessionEvent::ItemUpdated { item }
        } else {
            SessionEvent::ItemStarted { item }
        })?;
        self.emit_typed(TypedItemFact::Drafted {
            correlation,
            body: plan_body(plan),
        })
    }

    pub(crate) fn finish(&mut self) -> Result<(), ItemProjectionError> {
        self.finish_text()?;
        self.complete_typed_texts(None)?;
        for item_id in std::mem::take(&mut self.tool_order) {
            let already_finished = self
                .tool_records
                .get(&item_id)
                .is_some_and(AcpToolCallRecord::is_final);
            let correlation = (!already_finished).then(|| tool_correlation(&item_id));
            self.emit(SessionEvent::ItemCompleted { item_id })?;
            if let Some(correlation) = correlation {
                self.emit_typed(TypedItemFact::Completed { correlation })?;
            }
        }
        let plan_correlation = self.plan_correlation.take();
        if let Some(plan) = self.plan_item.take() {
            self.emit(SessionEvent::ItemCompleted {
                item_id: plan.item_id,
            })?;
            if let Some(correlation) = plan_correlation {
                self.emit_typed(TypedItemFact::Completed { correlation })?;
            }
        }
        Ok(())
    }

    pub(crate) fn observe_unknown(
        &mut self,
        source_kind: &str,
        content: Option<&str>,
    ) -> Result<(), ItemProjectionError> {
        self.finish_text()?;
        let text = content.unwrap_or("Unrecognized agent update");
        if text.len() > MAX_PROMPT_OUTPUT_BYTES {
            return Err(ItemProjectionError::OutputLimit);
        }
        let item = SessionItem {
            item_id: uuid::Uuid::now_v7().to_string(),
            kind: SessionItemKind::Unknown {
                source_kind: source_kind.to_owned(),
            },
            text: Some(text.to_owned()),
        };
        self.emit(SessionEvent::ItemStarted { item: item.clone() })?;
        self.emit(SessionEvent::ItemCompleted {
            item_id: item.item_id,
        })?;
        self.emit_typed_once(
            ItemFamily::SessionNote,
            session_body(SessionNoteKind::Other(source_kind), text.to_owned()),
        )
    }

    pub(crate) fn observe_usage(
        &mut self,
        params: &serde_json::Value,
    ) -> Result<(), ItemProjectionError> {
        let text = crate::provider_usage::usage_text(params);
        // Preserve the existing flat payload used by the account health observer.
        // Only the original decimal spelling feeds the session log.
        let flat = serde_json::from_value::<SessionUpdate>(params["update"].clone())
            .ok()
            .and_then(|update| match update {
                SessionUpdate::UsageUpdate(usage) => serde_json::to_string(&usage).ok(),
                _ => None,
            });
        self.emit_usage(&text, flat.as_deref().unwrap_or(&text))
    }

    fn emit_usage(&mut self, text: &str, flat: &str) -> Result<(), ItemProjectionError> {
        self.finish_text()?;
        if text.len() > MAX_PROMPT_OUTPUT_BYTES {
            return Err(ItemProjectionError::OutputLimit);
        }
        let usage = crate::provider_usage::ReportedUsage::parse(text);
        let item = SessionItem {
            item_id: uuid::Uuid::now_v7().to_string(),
            kind: SessionItemKind::Usage,
            text: Some(flat.to_owned()),
        };
        self.emit(SessionEvent::ItemStarted { item: item.clone() })?;
        self.emit(SessionEvent::ItemCompleted {
            item_id: item.item_id,
        })?;
        // Identical readings can still carry new account metadata on the flat stream.
        if self.last_usage.as_ref() == Some(&usage) {
            return Ok(());
        }
        for body in usage.bodies() {
            self.emit_typed_once(
                ItemFamily::SessionNote,
                session_event_model::DraftItemBody::Session(body),
            )?;
        }
        self.last_usage = Some(usage);
        Ok(())
    }

    fn emit_once(
        &mut self,
        kind: SessionItemKind,
        text: String,
    ) -> Result<(), ItemProjectionError> {
        self.finish_text()?;
        if text.len() > MAX_PROMPT_OUTPUT_BYTES {
            return Err(ItemProjectionError::OutputLimit);
        }
        let note = match &kind {
            SessionItemKind::ModeChange | SessionItemKind::ConfigChange => {
                SessionNoteKind::SettingChange
            }
            SessionItemKind::SessionInfo => SessionNoteKind::Other("sessionInfo"),
            _ => SessionNoteKind::Notice,
        };
        let body = session_body(note, text.clone());
        let item = SessionItem {
            item_id: uuid::Uuid::now_v7().to_string(),
            kind,
            text: Some(text),
        };
        self.emit(SessionEvent::ItemStarted { item: item.clone() })?;
        self.emit(SessionEvent::ItemCompleted {
            item_id: item.item_id,
        })?;
        self.emit_typed_once(ItemFamily::SessionNote, body)
    }
}

fn tool_correlation(tool_id: &str) -> ItemCorrelation {
    ItemCorrelation {
        family: ItemFamily::ToolCall,
        source_key: SourceItemKey::AgentNamed(tool_id.to_owned()),
    }
}

/// The agent's message-id family for a text item's kind.
const fn text_family(kind: &SessionItemKind) -> ItemFamily {
    match kind {
        SessionItemKind::UserMessage => ItemFamily::UserMessage,
        SessionItemKind::AgentThought => ItemFamily::AgentThought,
        _ => ItemFamily::AgentMessage,
    }
}

const fn tool_kind(kind: ToolKind) -> &'static str {
    match kind {
        ToolKind::Read => "read",
        ToolKind::Edit => "edit",
        ToolKind::Delete => "delete",
        ToolKind::Move => "move",
        ToolKind::Search => "search",
        ToolKind::Execute => "execute",
        ToolKind::Think => "think",
        ToolKind::Fetch => "fetch",
        ToolKind::SwitchMode => "switch_mode",
        _ => "other",
    }
}

const fn tool_status(status: AcpToolCallStatus) -> ToolCallStatus {
    match status {
        AcpToolCallStatus::Pending => ToolCallStatus::Pending,
        AcpToolCallStatus::InProgress => ToolCallStatus::InProgress,
        AcpToolCallStatus::Completed => ToolCallStatus::Completed,
        AcpToolCallStatus::Failed => ToolCallStatus::Failed,
        _ => ToolCallStatus::Pending,
    }
}

#[cfg(test)]
#[path = "provider_item_projection_node_tap_test.rs"]
mod node_tap_tests;
