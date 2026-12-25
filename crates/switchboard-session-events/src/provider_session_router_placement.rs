//! The Router's own user message in the typed view (B1): placed from the same count agent
//! items use, bound to the agent's echo of it, or adopting an echo the agent sent first.

use session_event_model::{DraftItemBody, ItemCorrelation};
use switchboard_session_payloads::{Item, ItemBody, ItemOrder, UserBody};

use super::super::router_user_message::{PlacedRouterUserMessage, RouterUserMessage, echoes};
use super::{
    PlacedBy, PlacedItem, StagedItemOwner, TypedItemChange, TypedItemRejected, TypedItemView,
    guarded_body,
};

impl TypedItemView {
    /// Places the Router's own user message at the next place, from the same count agent
    /// items use, as a finished item under the caller's id (B1). Its agent echo is awaited on
    /// its turn. When the agent already echoed it, the echo's item becomes the message and
    /// keeps the id and place it was given.
    pub(crate) fn place_router_user_message(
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
        self.router_placements_epoch = self.router_placements_epoch.wrapping_add(1);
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
            live_order: item.order,
            first_seen_at_ms: item.first_seen_at_ms,
        };
        self.emit(TypedItemChange::Placed(item), StagedItemOwner::Router);
        self.emit(
            TypedItemChange::Completed(placed.id.clone()),
            StagedItemOwner::Router,
        );
        Ok(placed)
    }

    /// The place of the oldest agent user message on the message's turn that echoes it and
    /// is not yet bound to a Router message: the agent echoed before the Router placed it.
    fn earlier_echo_of(&self, message: &RouterUserMessage) -> Option<u64> {
        self.items.iter().find_map(|(order, placed)| {
            let PlacedBy::Agent(_) = placed.placed_by else {
                return None;
            };
            // Never adopt an echo the session log adapter already finished (e.g. at turn end);
            // the command owner's ItemFinished save would hit ItemNotOpen (B4).
            if self.log_record.is_finished(&placed.item.id) {
                return None;
            }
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
        let original = self.log_record.saved_item(&item.id).unwrap_or(&item);
        let adopted = PlacedRouterUserMessage {
            id: item.id.clone(),
            order: original.order,
            live_order: item.order,
            first_seen_at_ms: original.first_seen_at_ms,
        };
        // Transfer ownership in the session log record explicitly so a subsequent turn end
        // (or projection replacement) leaves finishing this item to the command owner (B3).
        self.log_record.mark_adopted_by_router(&adopted.id);
        self.emit(TypedItemChange::Updated(item), StagedItemOwner::Router);
        if newly_completed {
            self.emit(
                TypedItemChange::Completed(adopted.id.clone()),
                StagedItemOwner::Router,
            );
        }
        Some(adopted)
    }

    /// The agent's first sight of a user message on the current turn that echoes a message
    /// the Router placed binds to the Router's item: no second place is given, and the
    /// Router's id, place and fields stay. Returns whether the echo was bound.
    pub(super) fn bind_router_echo(
        &mut self,
        correlation: &ItemCorrelation,
        body: &DraftItemBody,
    ) -> bool {
        let DraftItemBody::User(UserBody::Message { text, .. }) = body else {
            return false;
        };
        let Some(turn) = self.current_turn.as_ref() else {
            return false;
        };
        let Some(echo) = self.router_echoes.take_echoed(turn, text.text()) else {
            return false;
        };
        let order = echo.order;
        if !self.items.contains_key(&order) {
            return false;
        }
        if let Some(undo) = &mut self.allocator_undo {
            undo.record_removed_echo(echo);
            undo.record_item(order, self.items.get(&order));
            undo.record_correlation(
                correlation,
                self.order_by_correlation.get(correlation).copied(),
            );
        }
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
}
