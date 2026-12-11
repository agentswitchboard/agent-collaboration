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

use std::collections::{BTreeMap, HashMap};

use session_event_model::{
    DraftItemBody, ItemCorrelation, ItemFamily, SessionEvent, SourceItemKey, TypedItemFact,
};
use switchboard_session_payloads::{
    AssistantBody, DecimalCount, FirstSeenAtMs, GroupId, GroupPlace, Item, ItemBody, ItemId,
    ItemOrder, SessionBody, TurnId, UserBody,
};
use tokio::sync::broadcast;

use super::router_user_message::{
    AwaitedRouterEchoes, PlacedRouterUserMessage, RouterUserMessage, echoes,
};

/// The most an item may encode to: one watch frame carries it whole (D22).
pub const ITEM_LIMIT_BYTES: usize = 384 * 1024;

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

struct PlacedItem {
    item: Item,
    placed_by: PlacedBy,
    /// The group fixed at first sight, kept even if the last guard replaces the body.
    group: Option<GroupPlace>,
    completed: bool,
}

/// Who placed an item, and the agent's identity kept beside it.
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
}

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
    items: BTreeMap<u64, PlacedItem>,
    next_order: u64,
    open_group: Option<OpenGroup>,
    current_turn: Option<TurnId>,
    /// The Router's placed messages whose agent echo is still to come.
    router_echoes: AwaitedRouterEchoes,
    sender: broadcast::Sender<TypedItemChange>,
    subscriber_capacity: usize,
}

impl TypedItemView {
    pub(super) fn new(subscriber_capacity: usize) -> Self {
        let subscriber_capacity = subscriber_capacity.max(1);
        Self {
            named_ids: HashMap::new(),
            local_ids: HashMap::new(),
            order_by_correlation: HashMap::new(),
            items: BTreeMap::new(),
            next_order: 0,
            open_group: None,
            current_turn: None,
            router_echoes: AwaitedRouterEchoes::default(),
            sender: broadcast::channel(subscriber_capacity).0,
            subscriber_capacity,
        }
    }

    pub(super) fn snapshot(&self, replay_epoch: u64) -> TypedItemsSnapshot {
        TypedItemsSnapshot {
            replay_epoch,
            items: self
                .items
                .values()
                .map(|placed| placed.item.clone())
                .collect(),
        }
    }

    pub(super) fn attach(&self, replay_epoch: u64) -> TypedItemsAttachment {
        TypedItemsAttachment {
            snapshot: self.snapshot(replay_epoch),
            receiver: self.sender.subscribe(),
        }
    }

    /// The agent's identity kept beside the Router's id of a placed item.
    pub(super) fn correlation_of(&self, id: &ItemId) -> Option<ItemCorrelation> {
        self.items
            .values()
            .find(|placed| placed.item.id == *id)
            .and_then(|placed| placed.placed_by.correlation().cloned())
    }

    /// Turn boundaries from the chronological stream close the open assistant group. A
    /// turn's end also stops awaiting the echo of the Router's messages on it.
    pub(super) fn observe_event(&mut self, event: &SessionEvent) {
        match event {
            SessionEvent::TurnStarted { turn_id, .. } => {
                self.current_turn = turn_id.parse().ok();
                self.open_group = None;
            }
            SessionEvent::TurnEnded { turn_id, .. } => {
                let ended = turn_id.parse().ok().or_else(|| self.current_turn.take());
                if let Some(ended) = ended {
                    self.router_echoes.forget_turn(&ended);
                }
                self.current_turn = None;
                self.open_group = None;
            }
            _ => {}
        }
    }

    /// Places the Router's own user message at the next place, from the same count agent
    /// items use, as a finished item under the caller's id (B1). Its agent echo is awaited on
    /// its turn. When the agent already echoed it, the echo's item becomes the message and
    /// keeps the id and place it was given.
    pub(super) fn place_router_user_message(
        &mut self,
        message: RouterUserMessage,
    ) -> Result<PlacedRouterUserMessage, TypedItemRejected> {
        // One id names one item at one place (R24).
        if self
            .items
            .values()
            .any(|placed| placed.item.id == message.item_id)
        {
            return Err(TypedItemRejected);
        }
        if let Some(order) = self.earlier_echo_of(&message) {
            return self
                .adopt_earlier_echo(order, message)
                .ok_or(TypedItemRejected);
        }
        let RouterUserMessage {
            item_id,
            turn,
            text,
            sender,
            display_alias,
            body_ref,
            first_seen_at_ms,
            echo_match_text,
        } = message;
        self.open_group = None;
        let order = self.allocate_order();
        let mut item = Item {
            id: item_id,
            turn: Some(turn.clone()),
            order: ItemOrder::from(order),
            first_seen_at_ms,
            body: ItemBody::User {
                body: UserBody::Message {
                    text,
                    sender,
                    display_alias,
                    body_ref,
                },
            },
        };
        item.body = guarded_body(&item, item.body.clone());
        self.items.insert(
            order,
            PlacedItem {
                item: item.clone(),
                placed_by: PlacedBy::Router { echo: None },
                group: None,
                completed: true,
            },
        );
        self.router_echoes.await_echo(turn, echo_match_text, order);
        let placed = PlacedRouterUserMessage {
            id: item.id.clone(),
            order: item.order,
            first_seen_at_ms: item.first_seen_at_ms,
        };
        let _no_subscribers = self.sender.send(TypedItemChange::Placed(item));
        let _no_subscribers = self
            .sender
            .send(TypedItemChange::Completed(placed.id.clone()));
        Ok(placed)
    }

    /// The place of the oldest agent user message on the message's turn that echoes it and
    /// is not yet bound to a Router message: the agent echoed before the Router placed it.
    fn earlier_echo_of(&self, message: &RouterUserMessage) -> Option<u64> {
        self.items.iter().find_map(|(order, placed)| {
            let PlacedBy::Agent(_) = placed.placed_by else {
                return None;
            };
            let ItemBody::User {
                body: UserBody::Message { text, .. },
            } = &placed.item.body
            else {
                return None;
            };
            (placed.item.turn.as_ref() == Some(&message.turn)
                && echoes(&message.echo_match_text, text.text()))
            .then_some(*order)
        })
    }

    /// The agent's earlier echo becomes the Router's message: the item keeps the id, place and
    /// first sight the hub gave it (R25, M12), only its body is replaced by the Router's, and
    /// the echo's identity stays beside it so its later drafts and completion stay with it.
    /// Readers see the body change under the same id and place, then its completion.
    fn adopt_earlier_echo(
        &mut self,
        order: u64,
        message: RouterUserMessage,
    ) -> Option<PlacedRouterUserMessage> {
        let RouterUserMessage {
            text,
            sender,
            display_alias,
            body_ref,
            ..
        } = message;
        let placed = self.items.get_mut(&order)?;
        let echo = placed.placed_by.correlation().cloned();
        placed.placed_by = PlacedBy::Router { echo };
        let body = ItemBody::User {
            body: UserBody::Message {
                text,
                sender,
                display_alias,
                body_ref,
            },
        };
        placed.item.body = guarded_body(&placed.item, body);
        let newly_completed = !placed.completed;
        placed.completed = true;
        let item = placed.item.clone();
        let adopted = PlacedRouterUserMessage {
            id: item.id.clone(),
            order: item.order,
            first_seen_at_ms: item.first_seen_at_ms,
        };
        let _no_subscribers = self.sender.send(TypedItemChange::Updated(item));
        if newly_completed {
            let _no_subscribers = self
                .sender
                .send(TypedItemChange::Completed(adopted.id.clone()));
        }
        Some(adopted)
    }

    /// A new history number: old subscribers must attach again. With `replace_items` the
    /// items, their places and the harness handles go; agent-named ids stay (R25).
    pub(super) fn reset(&mut self, replay_epoch: u64, replace_items: bool) {
        let _no_subscribers = self.sender.send(TypedItemChange::Reset { replay_epoch });
        self.sender = broadcast::channel(self.subscriber_capacity).0;
        self.open_group = None;
        self.current_turn = None;
        self.router_echoes.clear();
        if replace_items {
            self.items.clear();
            self.order_by_correlation.clear();
            self.local_ids.clear();
            self.next_order = 0;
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
                let placed = self
                    .order_by_correlation
                    .get(&correlation)
                    .and_then(|order| self.items.get_mut(order));
                if let Some(placed) = placed
                    && !placed.completed
                {
                    placed.completed = true;
                    let _no_subscribers = self
                        .sender
                        .send(TypedItemChange::Completed(placed.item.id.clone()));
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
            if let Some(placed) = self.items.get_mut(&order) {
                placed.group = group;
                placed.item.body = guarded_body(&placed.item, body);
                let _no_subscribers = self
                    .sender
                    .send(TypedItemChange::Updated(placed.item.clone()));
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
        self.order_by_correlation.insert(correlation.clone(), order);
        self.items.insert(
            order,
            PlacedItem {
                item: item.clone(),
                placed_by: PlacedBy::Agent(correlation),
                group,
                completed: false,
            },
        );
        let _no_subscribers = self.sender.send(TypedItemChange::Placed(item));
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

    fn remember_router_id(&mut self, correlation: &ItemCorrelation, id: ItemId) {
        match &correlation.source_key {
            SourceItemKey::AgentNamed(name) => {
                self.named_ids
                    .insert((correlation.family, name.clone()), id);
            }
            SourceItemKey::LocalHandle(handle) => {
                self.local_ids.insert((correlation.family, *handle), id);
            }
        }
    }

    /// The agent's first sight of a user message on the current turn that echoes a message
    /// the Router placed binds to the Router's item: no second place is given, and the
    /// Router's id, place and fields stay. Returns whether the echo was bound.
    fn bind_router_echo(&mut self, correlation: &ItemCorrelation, body: &DraftItemBody) -> bool {
        let DraftItemBody::User(UserBody::Message { text, .. }) = body else {
            return false;
        };
        let Some(turn) = self.current_turn.as_ref() else {
            return false;
        };
        let Some(order) = self.router_echoes.take_echoed(turn, text.text()) else {
            return false;
        };
        let Some(placed) = self.items.get_mut(&order) else {
            return false;
        };
        placed.placed_by = PlacedBy::Router {
            echo: Some(correlation.clone()),
        };
        let id = placed.item.id.clone();
        self.order_by_correlation.insert(correlation.clone(), order);
        self.remember_router_id(correlation, id);
        true
    }

    fn allocate_order(&mut self) -> u64 {
        let order = self.next_order;
        self.next_order = self.next_order.saturating_add(1);
        order
    }
}

/// The last guard (D47): an item that would still encode over the item limit after every
/// part was cut is replaced at its id and place by a notice of its kind and full size.
fn guarded_body(item: &Item, body: ItemBody) -> ItemBody {
    let candidate = Item {
        body,
        ..item.clone()
    };
    let encoded_bytes = serde_json::to_vec(&candidate).map_or(usize::MAX, |encoded| encoded.len());
    if encoded_bytes <= ITEM_LIMIT_BYTES {
        return candidate.body;
    }
    ItemBody::Session {
        body: SessionBody::OversizedNotice {
            original_kind: body_kind(&candidate.body).to_owned(),
            full_bytes: DecimalCount::from(u64::try_from(encoded_bytes).unwrap_or(u64::MAX)),
        },
    }
}

/// The body's own kind, as written on the wire.
fn body_kind(body: &ItemBody) -> &'static str {
    match body {
        ItemBody::User {
            body: UserBody::Message { .. },
        } => "message",
        ItemBody::Assistant { body, .. } => match body {
            AssistantBody::Message { .. } => "message",
            AssistantBody::Thinking { .. } => "thinking",
            AssistantBody::ToolCall { .. } => "toolCall",
            AssistantBody::Plan { .. } => "plan",
            AssistantBody::Other { .. } => "other",
        },
        ItemBody::Session { body } => match body {
            SessionBody::Notice { .. } => "notice",
            SessionBody::SettingChange { .. } => "settingChange",
            SessionBody::Usage { .. } => "usage",
            SessionBody::OversizedNotice { .. } => "oversizedNotice",
            SessionBody::Other { .. } => "other",
        },
    }
}

fn new_item_id() -> Result<ItemId, TypedItemRejected> {
    uuid::Uuid::now_v7()
        .to_string()
        .parse()
        .map_err(|_| TypedItemRejected)
}

fn new_group_id() -> Result<GroupId, TypedItemRejected> {
    uuid::Uuid::now_v7()
        .to_string()
        .parse()
        .map_err(|_| TypedItemRejected)
}

#[cfg(test)]
#[path = "provider_session_typed_items_test.rs"]
mod tests;
