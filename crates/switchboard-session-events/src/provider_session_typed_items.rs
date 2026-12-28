//! The typed item view of one session: each item's Router id, fixed place and group.
//!
//! The hub alone gives ids and places (session-stream D25). An item's place is fixed when
//! the hub first sees it and later drafts replace only its body (R24). The agent's own id
//! is kept beside the Router's id, per family, across a reload of the session (R25). This
//! view sits beside the chronological event history; it never reorders `attach` (D11).
//! The Router's own user message for a prompt it sent takes its place from the same count,
//! and the agent's echo of it is bound to that place, never placed again (B1). An echo the
//! agent sent before the Router placed its message becomes the message: its id and place stay
//! as first given, and only its body is replaced (R25, M12).
//!
//! The view's allocator is the one owner of ids and places. An owner batch is staged against
//! it in the owner's order before its save, and what readers are shown changes only when the
//! inbox installs the staged changes of a saved batch (R47). Once the session has a log, no
//! place is given below the log's next item place, so items after a Router restart sort after
//! the ones saved before it.

use std::collections::{BTreeMap, HashMap};

use session_event_model::{
    DraftItemBody, ItemCorrelation, ItemFamily, SessionEvent, SourceItemKey, TypedItemFact,
};
use switchboard_session_payloads::{
    AssistantBody, FirstSeenAtMs, GroupPlace, Item, ItemBody, ItemId, ItemOrder, TurnId,
};
use tokio::sync::broadcast;

use super::router_user_message::AwaitedRouterEchoes;

#[path = "provider_session_router_placement.rs"]
mod router_placement;

#[path = "provider_session_item_guard.rs"]
mod item_guard;
pub use item_guard::{ITEM_LIMIT_BYTES, item_within_limit};
use item_guard::{guarded_body, new_group_id, new_item_id};

#[path = "provider_session_typed_items_shown.rs"]
mod shown;
use shown::ShownItems;
pub(crate) use shown::StagedItemOwner;
pub use shown::{StagedItemChange, StagedItemChanges};

#[path = "provider_session_item_log_adapter.rs"]
mod item_log_adapter;
pub(crate) use item_log_adapter::{ItemLogStep, ItemLogUndo, SessionLogItemRecord};

#[path = "provider_session_typed_items_undo.rs"]
mod undo;
pub(crate) use undo::TypedAllocatorUndo;

/// The typed items of a session in their fixed order, under the history's number.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TypedItemsSnapshot {
    /// Changes whenever ids the Router made may have changed (R25).
    pub replay_epoch: u64,
    pub items: Vec<Item>,
}

/// One change to the typed view, in the order the hub applied it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TypedItemChange {
    /// The hub saw the item for the first time and gave it its id and place.
    Placed(Item),
    /// A later body of an item already placed; its id, place and group are unchanged (R25).
    Updated(Item),
    /// The agent finished the item.
    Completed(ItemId),
    /// The view starts again under a new history number; attach again.
    Reset { replay_epoch: u64 },
}

/// A snapshot and the changes after it, taken together under the session's lock.
pub struct TypedItemsAttachment {
    pub snapshot: TypedItemsSnapshot,
    pub receiver: broadcast::Receiver<TypedItemChange>,
}

/// The hub could not make a valid id or time for an item.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct TypedItemRejected;

#[derive(Clone)]
struct PlacedItem {
    item: Item,
    placed_by: PlacedBy,
    /// The group fixed at first sight, kept even if the last guard replaces the body.
    group: Option<GroupPlace>,
    completed: bool,
}

/// Who placed an item, and the agent's identity kept beside it.
#[derive(Clone)]
enum PlacedBy {
    /// The agent's own item.
    Agent(ItemCorrelation),
    /// The Router's user message for a prompt it sent (B1); `echo` is the agent's copy of
    /// it once seen. The agent's later drafts never change the Router's item.
    Router { echo: Option<ItemCorrelation> },
}

impl PlacedBy {
    const fn correlation(&self) -> Option<&ItemCorrelation> {
        match self {
            Self::Agent(correlation) => Some(correlation),
            Self::Router { echo } => echo.as_ref(),
        }
    }

    fn owner(&self) -> StagedItemOwner {
        match self {
            Self::Agent(correlation) => StagedItemOwner::Agent(correlation.clone()),
            Self::Router { .. } => StagedItemOwner::Router,
        }
    }
}

#[derive(Clone)]
struct OpenGroup {
    place: GroupPlace,
    last_was_tool_call: bool,
}

pub(super) struct TypedItemView {
    /// The Router's id for each agent-named item; kept across reloads of the session.
    named_ids: HashMap<(ItemFamily, String), ItemId>,
    /// The Router's id for each harness handle; a handle lasts one run.
    local_ids: HashMap<(ItemFamily, u64), ItemId>,
    order_by_correlation: HashMap<ItemCorrelation, u64>,
    /// Every item the allocator has placed, staged batches included.
    items: BTreeMap<u64, PlacedItem>,
    next_order: u64,
    /// The lowest place a new item may take once the session's log is known: the log's next
    /// item place, then past every place given since. A reset never lowers it.
    place_floor: Option<u64>,
    open_group: Option<OpenGroup>,
    current_turn: Option<TurnId>,
    /// The Router's placed messages whose agent echo is still to come.
    router_echoes: AwaitedRouterEchoes,
    /// Incremented whenever the Router places a user message so rollbacks leave `open_group`
    /// closed after a concurrent Router placement (F2).
    pub(super) router_placements_epoch: u64,
    next_revision: u64,
    /// Changes made while an owner batch is staged, held for its install.
    staging: Option<Vec<StagedItemChange>>,
    /// Rollback record for allocator mutations made during the active staging pass (F2, F4).
    pub(super) allocator_undo: Option<TypedAllocatorUndo>,
    /// Set once the owner's publisher stages this view: from then on the allocator follows
    /// staged batches only, and applying a batch changes only what readers are shown.
    staged_by_owner: bool,
    shown: ShownItems,
    /// What the session log holds of each agent item (DEL-12).
    pub(super) log_record: SessionLogItemRecord,
}

impl TypedItemView {
    #[cfg(feature = "test-support")]
    pub(super) fn subscriber_count(&self) -> usize {
        self.shown.subscriber_count()
    }

    pub(super) fn new(subscriber_capacity: usize) -> Self {
        Self {
            named_ids: HashMap::new(),
            local_ids: HashMap::new(),
            order_by_correlation: HashMap::new(),
            items: BTreeMap::new(),
            next_order: 0,
            place_floor: None,
            open_group: None,
            current_turn: None,
            router_echoes: AwaitedRouterEchoes::default(),
            router_placements_epoch: 0,
            next_revision: 0,
            staging: None,
            allocator_undo: None,
            staged_by_owner: false,
            shown: ShownItems::new(subscriber_capacity),
            log_record: SessionLogItemRecord::default(),
        }
    }

    pub(super) fn snapshot(&self, replay_epoch: u64) -> TypedItemsSnapshot {
        self.shown.snapshot(replay_epoch)
    }

    pub(super) fn attach(&self, replay_epoch: u64) -> TypedItemsAttachment {
        self.shown.attach(replay_epoch)
    }

    /// The agent's identity kept beside the Router's id of a placed item.
    pub(super) fn correlation_of(&self, id: &ItemId) -> Option<ItemCorrelation> {
        self.items
            .values()
            .find(|placed| placed.item.id == *id)
            .and_then(|placed| placed.placed_by.correlation().cloned())
    }

    /// Whether the place floor still waits for the session log's next item place.
    pub(super) const fn needs_place_floor(&self) -> bool {
        self.place_floor.is_none()
    }

    /// No place below `next_item_place`, the session log's next place, is given from now on.
    pub(super) fn seed_place_floor(&mut self, next_item_place: u64) {
        let floor = self
            .place_floor
            .unwrap_or(0)
            .max(next_item_place)
            .max(self.next_order);
        self.place_floor = Some(floor);
    }

    /// Starts staging an owner batch: its changes are held for the batch's install, and every
    /// allocator mutation is recorded in `allocator_undo` for rollback on save failure (F2, F4).
    pub(super) fn begin_staging(&mut self) {
        self.staged_by_owner = true;
        self.staging = Some(Vec::new());
        self.allocator_undo = Some(TypedAllocatorUndo::new(self.router_placements_epoch));
    }

    /// The changes staged since the last take.
    pub(super) fn take_staged(&mut self) -> Vec<StagedItemChange> {
        self.staging
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    pub(super) fn end_staging(&mut self) -> TypedAllocatorUndo {
        self.staging = None;
        self.allocator_undo.take().unwrap_or_default()
    }

    /// Shows a saved batch's staged changes to readers.
    pub(super) fn install(&mut self, staged: StagedItemChanges) {
        for change in staged.changes {
            self.shown.install(change);
        }
    }

    /// Turn boundaries from the chronological stream close the open assistant group. A
    /// turn's end also stops awaiting the echo of the Router's messages on it. Once the owner
    /// stages the view, only a staged batch's events move the allocator.
    pub(super) fn observe_event(&mut self, event: &SessionEvent) {
        if self.staged_by_owner && self.staging.is_none() {
            return;
        }
        match event {
            SessionEvent::TurnStarted { turn_id, .. } => {
                if let Some(undo) = &mut self.allocator_undo {
                    undo.record_turn(&self.current_turn);
                    undo.record_open_group(&self.open_group);
                }
                self.current_turn = turn_id.parse().ok();
                self.open_group = None;
            }
            SessionEvent::TurnEnded { turn_id, .. } => {
                if let Some(undo) = &mut self.allocator_undo {
                    undo.record_turn(&self.current_turn);
                    undo.record_open_group(&self.open_group);
                }
                let ended = turn_id.parse().ok().or_else(|| self.current_turn.take());
                if let Some(ended) = ended {
                    let removed = self.router_echoes.forget_turn(&ended);
                    if let Some(undo) = &mut self.allocator_undo {
                        undo.record_removed_echoes(removed);
                    }
                }
                self.current_turn = None;
                self.open_group = None;
            }
            _ => {}
        }
    }

    /// A direct hub reset has no staged reset step. Retire its open items
    /// even when the owner alone may advance the allocator.
    pub(super) fn reset(&mut self, replay_epoch: u64, replace_items: bool) {
        self.reset_with_turn(replay_epoch, replace_items, None, false);
        if self.staged_by_owner && replace_items {
            let reset = self.log_reset_step(Default::default());
            self.log_record.plan_batch(vec![reset]);
        }
    }

    /// Resets shown items and (when unstaged) the allocator, preserving or restoring the active
    /// turn across a running-turn projection replacement (S3).
    pub(super) fn reset_with_turn(
        &mut self,
        replay_epoch: u64,
        replace_items: bool,
        active_turn_id: Option<&str>,
        turn_running: bool,
    ) {
        self.shown.reset(replay_epoch, replace_items);
        if !self.staged_by_owner {
            self.reset_allocator(replace_items, active_turn_id, turn_running);
        }
    }

    /// The allocator starts again: with `replace_items` and a continuing running turn, in-flight
    /// items of that turn keep their fixed id, order, group and local handle (F3, S3); when idle
    /// (or no turn is named), items, places and harness handles clear while agent-named ids and
    /// the place floor stay (R25). Implemented in `provider_session_typed_items_undo.rs`.
    pub(super) fn reset_allocator(
        &mut self,
        replace_items: bool,
        active_turn_id: Option<&str>,
        turn_running: bool,
    ) {
        if let Some(reset) = self.reset_allocator_impl(replace_items, active_turn_id, turn_running)
        {
            self.log_record.plan_batch(vec![reset]);
        }
    }

    pub(super) fn apply(
        &mut self,
        fact: TypedItemFact,
        observed_at_ms: u64,
    ) -> Result<(), TypedItemRejected> {
        match fact {
            TypedItemFact::Drafted { correlation, body } => {
                self.draft(correlation, body, observed_at_ms)
            }
            TypedItemFact::Completed { correlation } => {
                let order = self.order_by_correlation.get(&correlation).copied();
                let completed = order.and_then(|order| {
                    let needs_complete = self.items.get(&order).is_some_and(|p| !p.completed);
                    if !needs_complete {
                        return None;
                    }
                    if let Some(undo) = &mut self.allocator_undo {
                        undo.record_item(order, self.items.get(&order));
                    }
                    let placed = self.items.get_mut(&order)?;
                    placed.completed = true;
                    Some((placed.item.id.clone(), placed.placed_by.owner()))
                });
                if let Some((id, owner)) = completed {
                    self.emit(TypedItemChange::Completed(id), owner);
                }
                Ok(())
            }
        }
    }

    fn draft(
        &mut self,
        correlation: ItemCorrelation,
        body: DraftItemBody,
        observed_at_ms: u64,
    ) -> Result<(), TypedItemRejected> {
        if let Some(order) = self.order_by_correlation.get(&correlation).copied() {
            if self
                .items
                .get(&order)
                .is_some_and(|placed| matches!(placed.placed_by, PlacedBy::Router { .. }))
            {
                // The Router's message stands as it was placed; its echo never changes it.
                return Ok(());
            }
            let fixed_group = self
                .items
                .get(&order)
                .and_then(|placed| placed.group.clone());
            let (body, group) = self.place(body, fixed_group, false)?;
            if let Some(undo) = &mut self.allocator_undo {
                undo.record_item(order, self.items.get(&order));
            }
            let updated = self.items.get_mut(&order).map(|placed| {
                placed.group = group;
                placed.item.body = guarded_body(&placed.item, body);
                placed.item.clone()
            });
            if let Some(item) = updated {
                self.emit(
                    TypedItemChange::Updated(item),
                    StagedItemOwner::Agent(correlation),
                );
            }
            return Ok(());
        }
        if self.bind_router_echo(&correlation, &body) {
            return Ok(());
        }
        let (body, group) = self.place(body, None, true)?;
        let id = self.router_id(&correlation)?;
        let order = self.allocate_order();
        let first_seen_at_ms = FirstSeenAtMs::try_from(observed_at_ms.min(FirstSeenAtMs::MAX))
            .map_err(|_| TypedItemRejected)?;
        let mut item = Item {
            id,
            turn: self.current_turn.clone(),
            order: ItemOrder::from(order),
            first_seen_at_ms,
            body,
        };
        item.body = guarded_body(&item, item.body.clone());
        if let Some(undo) = &mut self.allocator_undo {
            undo.record_correlation(
                &correlation,
                self.order_by_correlation.get(&correlation).copied(),
            );
            undo.record_item(order, self.items.get(&order));
        }
        self.order_by_correlation.insert(correlation.clone(), order);
        self.items.insert(
            order,
            PlacedItem {
                item: item.clone(),
                placed_by: PlacedBy::Agent(correlation.clone()),
                group,
                completed: false,
            },
        );
        self.emit(
            TypedItemChange::Placed(item),
            StagedItemOwner::Agent(correlation),
        );
        Ok(())
    }

    /// The body under its group. A placed item keeps the group it was first given.
    fn place(
        &mut self,
        body: DraftItemBody,
        fixed_group: Option<GroupPlace>,
        first_sight: bool,
    ) -> Result<(ItemBody, Option<GroupPlace>), TypedItemRejected> {
        Ok(match body {
            DraftItemBody::User(body) => {
                if first_sight {
                    if let Some(undo) = &mut self.allocator_undo {
                        undo.record_open_group(&self.open_group);
                    }
                    self.open_group = None;
                }
                (ItemBody::User { body }, None)
            }
            DraftItemBody::Session(body) => (ItemBody::Session { body }, None),
            DraftItemBody::Assistant(body) => {
                let group = match fixed_group {
                    Some(group) => group,
                    None => self.join_group(&body)?,
                };
                (
                    ItemBody::Assistant {
                        group: group.clone(),
                        body,
                    },
                    Some(group),
                )
            }
        })
    }

    /// Assistant items join the open group; a message or thinking after a tool call opens
    /// a new group, and so does the first assistant item after a user item or turn start.
    fn join_group(&mut self, body: &AssistantBody) -> Result<GroupPlace, TypedItemRejected> {
        if let Some(undo) = &mut self.allocator_undo {
            undo.record_open_group(&self.open_group);
        }
        let is_text = matches!(
            body,
            AssistantBody::Message { .. } | AssistantBody::Thinking { .. }
        );
        let is_tool_call = matches!(body, AssistantBody::ToolCall { .. });
        let open = match self.open_group.take() {
            Some(open) if !(is_text && open.last_was_tool_call) => open,
            _ => OpenGroup {
                place: GroupPlace {
                    id: new_group_id()?,
                    order: ItemOrder::from(self.allocate_order()),
                },
                last_was_tool_call: false,
            },
        };
        let place = open.place.clone();
        self.open_group = Some(OpenGroup {
            place: open.place,
            last_was_tool_call: is_tool_call,
        });
        Ok(place)
    }

    fn router_id(&mut self, correlation: &ItemCorrelation) -> Result<ItemId, TypedItemRejected> {
        let ids = match &correlation.source_key {
            SourceItemKey::AgentNamed(name) => self
                .named_ids
                .get(&(correlation.family, name.clone()))
                .cloned(),
            SourceItemKey::LocalHandle(handle) => {
                self.local_ids.get(&(correlation.family, *handle)).cloned()
            }
        };
        if let Some(id) = ids {
            return Ok(id);
        }
        let id = new_item_id()?;
        self.remember_router_id(correlation, id.clone());
        Ok(id)
    }

    pub(super) fn remember_router_id(&mut self, correlation: &ItemCorrelation, id: ItemId) {
        match &correlation.source_key {
            SourceItemKey::AgentNamed(name) => {
                let key = (correlation.family, name.clone());
                if !self.named_ids.contains_key(&key)
                    && let Some(undo) = &mut self.allocator_undo
                {
                    undo.record_added_named_id(key.clone());
                }
                self.named_ids.insert(key, id);
            }
            SourceItemKey::LocalHandle(handle) => {
                let key = (correlation.family, *handle);
                if let Some(undo) = &mut self.allocator_undo {
                    undo.record_local_id(key, self.local_ids.get(&key));
                }
                self.local_ids.insert(key, id);
            }
        }
    }

    fn allocate_order(&mut self) -> u64 {
        let order = self
            .place_floor
            .map_or(self.next_order, |floor| self.next_order.max(floor));
        self.next_order = order.saturating_add(1);
        if let Some(floor) = &mut self.place_floor {
            *floor = (*floor).max(self.next_order);
        }
        order
    }

    /// Records one change: held for its batch's install while staging, else shown at once.
    fn emit(&mut self, change: TypedItemChange, owner: StagedItemOwner) {
        let staged = StagedItemChange {
            revision: self.next_revision,
            change,
            owner,
        };
        self.next_revision = self.next_revision.saturating_add(1);
        match &mut self.staging {
            Some(held) => held.push(staged),
            None => self.shown.install(staged),
        }
    }
}

#[cfg(test)]
#[path = "provider_session_typed_items_test.rs"]
mod tests;
