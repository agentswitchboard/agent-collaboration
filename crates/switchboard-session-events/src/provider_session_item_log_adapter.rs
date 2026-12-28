//! What the session log saves of the agent's typed items (DEL-12, R34, R37, R62).
//!
//! An owner batch is staged against the typed view; this adapter turns its staged changes and
//! lasting turn facts, in their order, into the log's events and the live text of open parts.
//! An item placed and finished in the same batch is saved once, finished. An item still being
//! written is opened with its streamed text empty and that text told as live text; its updates
//! add live text, and its finish saves the whole item. A finished item that changes again
//! is corrected. When a turn ends, every item of it still open is finished, or interrupted
//! when the turn was lost before the agent finished it.
//!
//! The Router's own user message is saved by the command owner, never here (R62). An agent
//! user message on a turn may yet become the Router's message (an echo seen before the Router
//! placed its own), so it is closed only at its turn's end: by then the Router has either
//! adopted it, and the command owner finishes it, or it is the agent's and is finished here.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use session_event_model::{ItemCorrelation, ItemFamily, SourceItemKey};
use switchboard_session_log::{SessionLogEventContext, SessionLogEventPayload, TurnEndOutcome};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, Item, ItemBody, ItemId, PartId, RawInput, ToolAction, ToolCall,
    ToolState, UserBody,
};

use super::{
    TypedItemChange,
    shown::{StagedItemChange, StagedItemOwner},
};
use crate::{LivePartKind, LiveTextAddition, session_log_writer::LiveTextStep};

/// One step of an owner batch, in the batch's order.
#[derive(Clone)]
pub(crate) enum ItemLogStep {
    /// A projection replacement keeps only continuing work active. Named
    /// items can be placed again against their original durable identities.
    Reset {
        continuing: HashSet<ItemId>,
        named: HashSet<ItemId>,
    },
    /// A lasting turn fact, saved as it is.
    Lasting(SessionLogEventPayload),
    /// A change the typed view staged for the agent's item or the Router's.
    Change(StagedItemChange),
}

/// What a batch saves and tells, and how to take back what it recorded if it is not saved.
/// Each live step carries the exact number of durable events already planned before it (`S2`).
#[derive(Debug, Default)]
pub(crate) struct ItemLogPlan {
    pub(crate) events: Vec<(SessionLogEventPayload, SessionLogEventContext)>,
    pub(crate) live: Vec<(usize, LiveTextStep)>,
    pub(crate) undo: ItemLogUndo,
}

/// Each item the batch touched as the record held it before.
#[derive(Debug, Default)]
pub(crate) struct ItemLogUndo {
    tool_confirmation: Option<Arc<AtomicBool>>,
    history_epoch: u64,
    prior: Vec<(ItemId, Option<LoggedItem>)>,
}

impl ItemLogUndo {
    /// The owner resolved the entire group, including any retries by event ID.
    pub(crate) fn confirm_tools(&self) {
        if let Some(confirmed) = &self.tool_confirmation {
            confirmed.store(true, Ordering::Release);
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LoggedState {
    Open,
    /// Not eligible for a wait. In this same durable history, the original
    /// turn can still close the item, or a named replay can continue it.
    Detached,
    Finished,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct PartCursor {
    part_revision: u32,
    /// The text told so far for this revision.
    sent: String,
}

#[derive(Clone, Debug)]
struct LoggedItem {
    state: LoggedState,
    tool: Option<SavedTool>,
    latest: Item,
    completed: bool,
    context: SessionLogEventContext,
    parts: BTreeMap<PartId, PartCursor>,
}

/// What the session log holds of each agent item of one session.
#[derive(Debug, Default)]
pub(crate) struct SessionLogItemRecord {
    history_epoch: u64,
    items: HashMap<ItemId, LoggedItem>,
    /// Agent echoes the Router adopted as its own user messages: owned by the command owner
    /// (R62), tracked explicitly here so replacing the typed allocator never confuses open
    /// agent items with Router-adopted ones (B3).
    adopted_by_router: HashSet<ItemId>,
}

/// One batch's work against the record.
struct BatchPlanner<'record> {
    record: &'record mut SessionLogItemRecord,
    plan: ItemLogPlan,
    touched: HashSet<ItemId>,
    /// Items the batch also finishes, so their first sight is saved once, finished.
    finished_in_batch: HashSet<ItemId>,
    /// Items first seen in this batch and saved at their finish.
    pending: HashMap<ItemId, (Item, SessionLogEventContext)>,
}

// The initial opening and at most one refresh at each of three boundaries.
// Never retain an extra copy of the tool's output.
#[derive(Clone, Debug)]
struct SavedTool {
    owner_confirmation: Option<Arc<AtomicBool>>,
    description: Arc<ToolCall>,
    input_seen: bool,
    approval_seen: bool,
    running_seen: bool,
}

enum Checkpoint {
    Update { started: bool },
    Approval,
}

fn call_of(item: &Item) -> Option<&ToolCall> {
    match &item.body {
        ItemBody::Assistant {
            body: AssistantBody::ToolCall { call },
            ..
        } => Some(call),
        _ => None,
    }
}

fn running(item: &Item) -> bool {
    call_of(item).is_some_and(|call| matches!(call.state, ToolState::Running { .. }))
}

fn has_input(call: &ToolCall) -> bool {
    match &call.action {
        ToolAction::NotReported
        | ToolAction::Other {
            input: RawInput::NotReported,
        } => false,
        ToolAction::Other {
            input: RawInput::Value { value },
        } => match value {
            serde_json::Value::Null => false,
            serde_json::Value::Object(fields) => !fields.is_empty(),
            serde_json::Value::Array(items) => !items.is_empty(),
            serde_json::Value::String(text) => !text.is_empty(),
            _ => true,
        },
        _ => true,
    }
}

fn description(call: &ToolCall) -> Arc<ToolCall> {
    Arc::new(ToolCall {
        state: ToolState::Pending,
        ..call.clone()
    })
}

impl SavedTool {
    fn initial(item: &Item) -> Option<Self> {
        let call = call_of(item)?;
        Some(Self {
            owner_confirmation: None,
            description: description(call),
            input_seen: has_input(call),
            approval_seen: false,
            running_seen: running(item),
        })
    }
}

impl LoggedItem {
    fn description_change(
        &mut self,
        checkpoint: Checkpoint,
    ) -> Option<(SessionLogEventPayload, SessionLogEventContext)> {
        let saved = self.tool.as_mut()?;
        let call = call_of(&self.latest)?;
        if !self.parts.is_empty()
            || !matches!(call.state, ToolState::Pending | ToolState::Running { .. })
        {
            return None;
        }
        let due = match checkpoint {
            Checkpoint::Approval => !std::mem::replace(&mut saved.approval_seen, true),
            Checkpoint::Update { started } => {
                let input = !saved.input_seen && has_input(call);
                let run = started && !saved.running_seen;
                saved.input_seen |= input;
                saved.running_seen |= run;
                input || run
            }
        };
        if !due {
            return None;
        }
        let next = description(call);
        if saved.description == next {
            return None;
        }
        saved.description = next;
        Some((
            SessionLogEventPayload::ItemOpened {
                item: without_streamed_text(&self.latest),
            },
            SessionLogEventContext {
                refresh_open_tool: true,
                ..self.context.clone()
            },
        ))
    }
}

/// A failed wait save can undo just its checkpoint, without rolling back later text.
pub(crate) struct ApprovalUndo {
    item: ItemId,
    prior: Arc<ToolCall>,
    proposed: Arc<ToolCall>,
}

impl SessionLogItemRecord {
    pub(crate) fn replace_history(&mut self) {
        *self = Self {
            history_epoch: self.history_epoch.wrapping_add(1),
            ..Self::default()
        };
    }

    pub(crate) fn undo_approval(&mut self, undo: ApprovalUndo) {
        if let Some(saved) = self
            .items
            .get_mut(&undo.item)
            .and_then(|logged| logged.tool.as_mut())
            && Arc::ptr_eq(&saved.description, &undo.proposed)
        {
            saved.description = undo.prior;
            saved.approval_seen = false;
        }
    }

    pub(crate) fn approval_description(
        &mut self,
        wait: &SessionLogEventPayload,
    ) -> Option<(SessionLogEventPayload, SessionLogEventContext, ApprovalUndo)> {
        let SessionLogEventPayload::ApprovalWaitOpened {
            turn_id: Some(turn),
            item_id: Some(id),
            ..
        } = wait
        else {
            return None;
        };
        let item = self.items.values_mut().find(|logged| {
            logged.state == LoggedState::Open
                && logged.latest.turn.as_ref() == Some(turn)
                && logged.context.agent_tool_call_id.as_deref() == Some(id.as_str())
        })?;
        let tool = item.tool.as_ref()?;
        if tool
            .owner_confirmation
            .as_ref()
            .is_some_and(|confirmed| !confirmed.load(Ordering::Acquire))
        {
            return None;
        }
        let prior = tool.description.clone();
        let (payload, context) = item.description_change(Checkpoint::Approval)?;
        let undo = ApprovalUndo {
            item: item.latest.id.clone(),
            prior,
            proposed: item.tool.as_ref()?.description.clone(),
        };
        Some((payload, context, undo))
    }

    /// The log's item retains its original place and first sight across view rebuilds.
    pub(super) fn saved_item(&self, id: &ItemId) -> Option<&Item> {
        self.items.get(id).map(|logged| &logged.latest)
    }

    /// Whether the adapter has already finished `id` in the session log.
    pub(crate) fn is_finished(&self, id: &ItemId) -> bool {
        self.items
            .get(id)
            .is_some_and(|logged| logged.state == LoggedState::Finished)
    }

    /// Records that the Router adopted `id` as its own user message: the command owner now
    /// owns finishing it, and no turn end or revert may close or resurrect it as an agent item.
    pub(crate) fn mark_adopted_by_router(&mut self, id: &ItemId) {
        self.items.remove(id);
        self.adopted_by_router.insert(id.clone());
    }

    /// Whether `id` has been adopted by the Router's command owner (F2 rollback guard).
    pub(crate) fn is_adopted_by_router(&self, id: &ItemId) -> bool {
        self.adopted_by_router.contains(id)
    }

    /// The events and live text of one batch's `steps`.
    pub(crate) fn plan_batch(&mut self, steps: Vec<ItemLogStep>) -> ItemLogPlan {
        let finished_in_batch = steps
            .iter()
            .filter_map(|step| match step {
                ItemLogStep::Change(StagedItemChange {
                    change: TypedItemChange::Completed(id),
                    ..
                }) => Some(id.clone()),
                _ => None,
            })
            .collect();
        let mut planner = BatchPlanner {
            record: self,
            plan: ItemLogPlan::default(),
            touched: HashSet::new(),
            finished_in_batch,
            pending: HashMap::new(),
        };
        planner.plan.undo.history_epoch = planner.record.history_epoch;
        for step in steps {
            match step {
                ItemLogStep::Reset { continuing, named } => planner.reset(&continuing, &named),
                ItemLogStep::Lasting(payload) => planner.lasting(payload),
                ItemLogStep::Change(staged) => planner.change(staged),
            }
        }
        planner.plan
    }

    /// A wait can run while the owner is awaiting its receipt. Only the
    /// touched tools are provisional. Rollback restores their prior checkpoint.
    pub(crate) fn defer_tool_refreshes(&mut self, undo: &mut ItemLogUndo) {
        for (id, _) in &undo.prior {
            if let Some(tool) = self
                .items
                .get_mut(id)
                .and_then(|logged| logged.tool.as_mut())
            {
                let confirmed = undo.tool_confirmation.get_or_insert_with(Default::default);
                tool.owner_confirmation = Some(Arc::clone(confirmed));
            }
        }
    }

    /// Takes back what a batch recorded: its save did not land.
    pub(crate) fn revert(&mut self, undo: ItemLogUndo) {
        if undo.history_epoch != self.history_epoch {
            return;
        }
        for (id, prior) in undo.prior.into_iter().rev() {
            if self.adopted_by_router.contains(&id) {
                continue;
            }
            match prior {
                Some(prior) => {
                    self.items.insert(id, prior);
                }
                None => {
                    self.items.remove(&id);
                }
            }
        }
    }
}

impl BatchPlanner<'_> {
    fn touch(&mut self, id: &ItemId) {
        if self.touched.insert(id.clone()) {
            let prior = self.record.items.get(id).cloned();
            self.plan.undo.prior.push((id.clone(), prior));
        }
    }

    fn save(&mut self, payload: SessionLogEventPayload, context: SessionLogEventContext) {
        self.plan.events.push((payload, context));
    }

    fn record_live(&mut self, steps: Vec<LiveTextStep>) {
        let at = self.plan.events.len();
        self.plan
            .live
            .extend(steps.into_iter().map(|step| (at, step)));
    }

    fn reset(&mut self, continuing: &HashSet<ItemId>, named: &HashSet<ItemId>) {
        let retired: Vec<_> = self
            .record
            .items
            .iter()
            .filter(|(id, item)| {
                !continuing.contains(*id)
                    && (item.state == LoggedState::Open
                        || (item.state == LoggedState::Finished && !named.contains(*id)))
            })
            .map(|(id, item)| {
                let owes_close = item.state == LoggedState::Open && item.latest.turn.is_some();
                (id.clone(), named.contains(id) || owes_close)
            })
            .collect();
        for (id, retain) in retired {
            self.touch(&id);
            if retain {
                if let Some(item) = self.record.items.get_mut(&id) {
                    item.state = LoggedState::Detached;
                }
            } else {
                self.record.items.remove(&id);
            }
        }
    }

    fn lasting(&mut self, payload: SessionLogEventPayload) {
        if let SessionLogEventPayload::TurnEnded { turn_id, outcome } = &payload {
            let mut closing: Vec<(u64, ItemId)> = self
                .record
                .items
                .iter()
                .filter(|(_, logged)| {
                    logged.state != LoggedState::Finished
                        && logged.latest.turn.as_ref() == Some(turn_id)
                })
                .map(|(id, logged)| (logged.latest.order.get(), id.clone()))
                .collect();
            closing.sort();
            for (_, id) in closing {
                self.touch(&id);
                let lost = *outcome == TurnEndOutcome::Lost;
                if let Some(logged) = self.record.items.get_mut(&id) {
                    logged.state = LoggedState::Finished;
                    logged.tool = None;
                    logged.parts.clear();
                    let item = logged.latest.clone();
                    let close = if logged.completed || !lost {
                        SessionLogEventPayload::ItemFinished { item }
                    } else {
                        SessionLogEventPayload::ItemInterrupted { item }
                    };
                    let context = logged.context.clone();
                    self.save(close, context);
                }
            }
        }
        self.save(payload, SessionLogEventContext::default());
    }

    fn change(&mut self, staged: StagedItemChange) {
        let StagedItemChange { change, owner, .. } = staged;
        let correlation = match owner {
            StagedItemOwner::Agent(correlation) => correlation,
            StagedItemOwner::Router => {
                // The Router's message is the command owner's to save (R62).
                let id = match &change {
                    TypedItemChange::Placed(item) | TypedItemChange::Updated(item) => {
                        Some(item.id.clone())
                    }
                    TypedItemChange::Completed(id) => Some(id.clone()),
                    TypedItemChange::Reset { .. } => None,
                };
                if let Some(id) = id {
                    self.touch(&id);
                    self.record.items.remove(&id);
                    self.pending.remove(&id);
                }
                return;
            }
        };
        match change {
            TypedItemChange::Placed(item) | TypedItemChange::Updated(item) => {
                self.body(item, &correlation);
            }
            TypedItemChange::Completed(id) => self.completed(&id),
            TypedItemChange::Reset { .. } => {}
        }
    }

    fn body(&mut self, mut item: Item, correlation: &ItemCorrelation) {
        let id = item.id.clone();
        if self.record.adopted_by_router.contains(&id) {
            return;
        }
        self.touch(&id);
        if let Some(pending) = self.pending.get_mut(&id) {
            pending.0 = item;
            return;
        }
        let Some(logged) = self.record.items.get_mut(&id) else {
            let context = agent_context(correlation);
            if self.finished_in_batch.contains(&id) && !closes_at_turn_end(&item) {
                self.pending.insert(id, (item, context));
            } else {
                self.open(item, context);
            }
            return;
        };
        // A replay or projection reset can place the same named item again. Its first
        // save fixes its position and origin in the log, even while it is still open.
        item.order = logged.latest.order;
        item.turn.clone_from(&logged.latest.turn);
        item.first_seen_at_ms = logged.latest.first_seen_at_ms;
        if let (ItemBody::Assistant { group, .. }, ItemBody::Assistant { group: saved, .. }) =
            (&mut item.body, &logged.latest.body)
        {
            group.clone_from(saved);
        }
        match logged.state {
            LoggedState::Finished => {
                if logged.latest != item {
                    logged.latest = item.clone();
                    let context = logged.context.clone();
                    self.save(SessionLogEventPayload::ItemCorrected { item }, context);
                }
            }
            LoggedState::Open | LoggedState::Detached => {
                logged.state = LoggedState::Open;
                // Decide before advancing the live cursor. A joint input/output update
                // publishes the new description before the first output byte.
                let started = running(&item) && !running(&logged.latest);
                logged.latest = item;
                let update = logged.description_change(Checkpoint::Update { started });
                let steps = tell_parts(&logged.latest, &mut logged.parts);
                if let Some((payload, context)) = update {
                    self.save(payload, context);
                }
                self.record_live(steps);
            }
        }
    }

    fn open(&mut self, item: Item, context: SessionLogEventContext) {
        let mut parts = BTreeMap::new();
        let steps = tell_parts(&item, &mut parts);
        self.save(
            SessionLogEventPayload::ItemOpened {
                item: without_streamed_text(&item),
            },
            context.clone(),
        );
        self.record_live(steps);
        self.record.items.insert(
            item.id.clone(),
            LoggedItem {
                state: LoggedState::Open,
                tool: SavedTool::initial(&item),
                latest: item,
                completed: false,
                context,
                parts,
            },
        );
    }

    /// Saves an item the log has not held, finished, in one event.
    fn finish_whole(&mut self, item: Item, context: SessionLogEventContext, completed: bool) {
        self.save(
            SessionLogEventPayload::ItemFinished { item: item.clone() },
            context.clone(),
        );
        self.record.items.insert(
            item.id.clone(),
            LoggedItem {
                state: LoggedState::Finished,
                tool: None,
                latest: item,
                completed,
                context,
                parts: BTreeMap::new(),
            },
        );
    }

    fn completed(&mut self, id: &ItemId) {
        if self.record.adopted_by_router.contains(id) {
            return;
        }
        self.touch(id);
        if let Some((item, context)) = self.pending.remove(id) {
            self.finish_whole(item, context, true);
            return;
        }
        let Some(logged) = self.record.items.get_mut(id) else {
            return;
        };
        logged.completed = true;
        if logged.state == LoggedState::Finished || closes_at_turn_end(&logged.latest) {
            return;
        }
        logged.state = LoggedState::Finished;
        logged.tool = None;
        logged.parts.clear();
        let item = logged.latest.clone();
        let context = logged.context.clone();
        self.save(SessionLogEventPayload::ItemFinished { item }, context);
    }
}

/// An agent user message on a turn may still become the Router's message (see the module).
const fn closes_at_turn_end(item: &Item) -> bool {
    matches!(item.body, ItemBody::User { .. }) && item.turn.is_some()
}

/// The agent's own ids saved beside the item (R25).
fn agent_context(correlation: &ItemCorrelation) -> SessionLogEventContext {
    let SourceItemKey::AgentNamed(name) = &correlation.source_key else {
        return SessionLogEventContext::default();
    };
    match correlation.family {
        ItemFamily::AgentMessage | ItemFamily::AgentThought | ItemFamily::UserMessage => {
            SessionLogEventContext {
                agent_message_id: Some(name.clone()),
                ..SessionLogEventContext::default()
            }
        }
        ItemFamily::ToolCall => SessionLogEventContext {
            agent_tool_call_id: Some(name.clone()),
            ..SessionLogEventContext::default()
        },
        ItemFamily::Plan | ItemFamily::SessionNote => SessionLogEventContext::default(),
    }
}

const TEXT_PART: &str = "text";
const TOOL_OUTPUT_PART: &str = "toolOutput";

/// The item's text still arriving, by part: a message's or thinking's text, and a running
/// tool's output so far.
fn streamed_parts(item: &Item) -> Vec<(&'static str, LivePartKind, &str)> {
    match &item.body {
        ItemBody::User {
            body: UserBody::Message { text, .. },
        }
        | ItemBody::Assistant {
            body: AssistantBody::Message { text } | AssistantBody::Thinking { text },
            ..
        } => vec![(TEXT_PART, LivePartKind::Text, text.text())],
        ItemBody::Assistant {
            body: AssistantBody::ToolCall { call },
            ..
        } => match &call.state {
            ToolState::Running {
                output_so_far: Some(output),
            } => vec![(TOOL_OUTPUT_PART, LivePartKind::ToolOutput, output.text())],
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// The item as opened: its streamed text is told as live text, never saved twice.
fn without_streamed_text(item: &Item) -> Item {
    let mut opened = item.clone();
    match &mut opened.body {
        ItemBody::User {
            body: UserBody::Message { text, .. },
        }
        | ItemBody::Assistant {
            body: AssistantBody::Message { text } | AssistantBody::Thinking { text },
            ..
        } => *text = BoundedText::whole(""),
        ItemBody::Assistant {
            body: AssistantBody::ToolCall { call },
            ..
        } => {
            if let ToolState::Running { output_so_far } = &mut call.state {
                *output_so_far = None;
            }
        }
        _ => {}
    }
    opened
}

/// The live text that brings each part from what was told to the item's text now: what was
/// added to it, or, when the text no longer continues what was told, a new revision whole.
fn tell_parts(item: &Item, parts: &mut BTreeMap<PartId, PartCursor>) -> Vec<LiveTextStep> {
    let mut steps = Vec::new();
    for (part, kind, text) in streamed_parts(item) {
        let Ok(part_id) = part.parse::<PartId>() else {
            continue;
        };
        let cursor = parts.get(&part_id);
        let continued = cursor.and_then(|cursor| {
            text.strip_prefix(cursor.sent.as_str())
                .map(|added| (cursor.part_revision, cursor.sent.len(), added))
        });
        let (part_revision, from, added) = match continued {
            Some((_, _, "")) => continue,
            Some(continued) => continued,
            None => {
                let part_revision =
                    cursor.map_or(1, |cursor| cursor.part_revision.saturating_add(1));
                steps.push(LiveTextStep::Begin {
                    item_id: item.id.clone(),
                    part_id: part_id.clone(),
                    kind,
                    part_revision,
                });
                (part_revision, 0, text)
            }
        };
        if let (false, Ok(from_byte)) = (added.is_empty(), u32::try_from(from)) {
            steps.push(LiveTextStep::Append(LiveTextAddition {
                item_id: item.id.clone(),
                part_id: part_id.clone(),
                part_revision,
                from_byte,
                text: added.to_owned(),
            }));
        }
        parts.insert(
            part_id,
            PartCursor {
                part_revision,
                sent: text.to_owned(),
            },
        );
    }
    steps
}

#[cfg(test)]
#[path = "provider_session_item_log_adapter_test.rs"]
mod tests;
