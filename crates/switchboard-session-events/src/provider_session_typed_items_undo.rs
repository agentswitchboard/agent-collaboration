//! Rollback record for mutations made to [`TypedItemView`]'s allocator while staging one batch
//! (F2, F4): restores turn, open group, placed items, correlation map, id caches, and awaited
//! router echoes while keeping monotonic counters (`next_order`, `place_floor`, `next_revision`)
//! and any Router-placed/adopted items intact.

use std::collections::{BTreeMap, HashMap, HashSet};

use session_event_model::{ItemCorrelation, ItemFamily, SourceItemKey};
use switchboard_session_payloads::{ItemId, TurnId};

use super::super::router_user_message::AwaitedEcho;
use super::{ItemLogStep, OpenGroup, PlacedBy, PlacedItem, TypedItemView};

/// Exact prior state for every allocator field touched while staging one owner batch.
#[derive(Default)]
pub(crate) struct TypedAllocatorUndo {
    router_epoch_at_stage: u64,
    prior_turn: Option<Option<TurnId>>,
    prior_open_group: Option<Option<OpenGroup>>,
    items: BTreeMap<u64, Option<PlacedItem>>,
    correlations: HashMap<ItemCorrelation, Option<u64>>,
    added_named_ids: Vec<(ItemFamily, String)>,
    local_ids: HashMap<(ItemFamily, u64), Option<ItemId>>,
    removed_echoes: Vec<AwaitedEcho>,
}

impl TypedAllocatorUndo {
    pub(super) fn new(router_epoch: u64) -> Self {
        Self {
            router_epoch_at_stage: router_epoch,
            ..Self::default()
        }
    }

    pub(super) fn record_turn(&mut self, current: &Option<TurnId>) {
        self.prior_turn.get_or_insert_with(|| current.clone());
    }

    pub(super) fn record_open_group(&mut self, current: &Option<OpenGroup>) {
        self.prior_open_group.get_or_insert_with(|| current.clone());
    }

    pub(super) fn record_item(&mut self, order: u64, current: Option<&PlacedItem>) {
        self.items.entry(order).or_insert_with(|| current.cloned());
    }

    pub(super) fn record_correlation(
        &mut self,
        correlation: &ItemCorrelation,
        current: Option<u64>,
    ) {
        self.correlations
            .entry(correlation.clone())
            .or_insert(current);
    }

    pub(super) fn record_added_named_id(&mut self, key: (ItemFamily, String)) {
        self.added_named_ids.push(key);
    }

    pub(super) fn record_local_id(&mut self, key: (ItemFamily, u64), current: Option<&ItemId>) {
        self.local_ids
            .entry(key)
            .or_insert_with(|| current.cloned());
    }

    pub(super) fn record_removed_echoes(&mut self, echoes: Vec<AwaitedEcho>) {
        self.removed_echoes.extend(echoes);
    }

    pub(super) fn record_removed_echo(&mut self, echo: AwaitedEcho) {
        self.removed_echoes.push(echo);
    }
}

impl TypedItemView {
    /// Resets the allocator on projection replacement while retaining in-flight items (fixed id,
    /// order, group, and local handle) of the same continuing running turn (F3, S3).
    /// The returned step belongs at the reset's exact position in the log plan,
    /// so earlier facts in the same batch and rollback see the same boundary.
    pub(in crate::provider_session_event_hub) fn reset_allocator_impl(
        &mut self,
        replace_items: bool,
        active_turn_id: Option<&str>,
        turn_running: bool,
    ) -> Option<ItemLogStep> {
        if let Some(undo) = &mut self.allocator_undo {
            undo.record_turn(&self.current_turn);
            undo.record_open_group(&self.open_group);
        }
        let preserved_turn = active_turn_id
            .and_then(|id| id.parse().ok())
            .or_else(|| turn_running.then(|| self.current_turn.clone()).flatten());
        self.current_turn = preserved_turn.clone();
        let cleared_echoes = if turn_running && let Some(turn) = &preserved_turn {
            self.router_echoes.retain_turn(turn)
        } else {
            self.router_echoes.take_all()
        };
        if let Some(undo) = &mut self.allocator_undo {
            undo.record_removed_echoes(cleared_echoes);
        }
        if !replace_items {
            self.open_group = None;
            return None;
        }
        if turn_running && let Some(turn) = &preserved_turn {
            let drop_orders: Vec<u64> = self
                .items
                .iter()
                .filter(|(_, placed)| {
                    !(placed.item.turn.as_ref() == Some(turn)
                        && (!placed.completed
                            || matches!(placed.placed_by, PlacedBy::Router { .. })))
                })
                .map(|(&order, _)| order)
                .collect();
            for order in drop_orders {
                let prior = self.items.remove(&order);
                if let Some(undo) = &mut self.allocator_undo {
                    undo.record_item(order, prior.as_ref());
                }
            }
            let drop_corrs: Vec<ItemCorrelation> = self
                .order_by_correlation
                .iter()
                .filter(|(_, order)| !self.items.contains_key(order))
                .map(|(corr, _)| corr.clone())
                .collect();
            for corr in drop_corrs {
                let prior = self.order_by_correlation.remove(&corr);
                if let Some(undo) = &mut self.allocator_undo {
                    undo.record_correlation(&corr, prior);
                }
            }
            let retained_locals: HashSet<(ItemFamily, u64)> = self
                .order_by_correlation
                .keys()
                .filter_map(|corr| match corr.source_key {
                    SourceItemKey::LocalHandle(handle) => Some((corr.family, handle)),
                    SourceItemKey::AgentNamed(_) => None,
                })
                .collect();
            let drop_locals: Vec<(ItemFamily, u64)> = self
                .local_ids
                .keys()
                .filter(|key| !retained_locals.contains(key))
                .copied()
                .collect();
            for key in drop_locals {
                let prior = self.local_ids.remove(&key);
                if let Some(undo) = &mut self.allocator_undo {
                    undo.record_local_id(key, prior.as_ref());
                }
            }
            let retain_group = self.open_group.as_ref().is_some_and(|open| {
                self.items.values().any(|placed| {
                    placed
                        .group
                        .as_ref()
                        .is_some_and(|group| group.id == open.place.id)
                })
            });
            if !retain_group {
                self.open_group = None;
            }
            self.next_order = self
                .items
                .keys()
                .next_back()
                .map_or(0, |last| last.saturating_add(1));
        } else {
            self.open_group = None;
            if let Some(undo) = &mut self.allocator_undo {
                for (&order, placed) in &self.items {
                    undo.record_item(order, Some(placed));
                }
                for (corr, &order) in &self.order_by_correlation {
                    undo.record_correlation(corr, Some(order));
                }
                for (&key, id) in &self.local_ids {
                    undo.record_local_id(key, Some(id));
                }
            }
            self.items.clear();
            self.order_by_correlation.clear();
            self.local_ids.clear();
            self.next_order = 0;
        }
        Some(
            self.log_reset_step(
                self.items
                    .values()
                    .map(|placed| placed.item.id.clone())
                    .collect(),
            ),
        )
    }

    pub(super) fn log_reset_step(&self, continuing: HashSet<ItemId>) -> ItemLogStep {
        ItemLogStep::Reset {
            continuing,
            named: self.named_ids.values().cloned().collect(),
        }
    }

    /// Reverts the allocator mutations recorded while staging one batch.
    ///
    /// Monotonic counters (`next_order`, `place_floor`, `next_revision`) never move backward, and
    /// any Router-placed or Router-adopted item created while `SessionHistory` was unlocked stays
    /// untouched.
    pub(crate) fn revert_allocator(&mut self, undo: TypedAllocatorUndo) {
        let router_placed_since = self.router_placements_epoch != undo.router_epoch_at_stage;
        if let Some(prior_turn) = undo.prior_turn {
            self.current_turn = prior_turn;
        }
        if !router_placed_since && let Some(prior_open_group) = undo.prior_open_group {
            self.open_group = prior_open_group;
        }

        // Restore `items` first without clobbering any Router-owned or Router-adopted item that
        // was placed/adopted after this batch was staged.
        let mut protected_orders = Vec::new();
        for (order, prior_placed) in undo.items {
            let currently_router_owned = self.items.get(&order).is_some_and(|cur| {
                matches!(cur.placed_by, PlacedBy::Router { .. })
                    || self.log_record.is_adopted_by_router(&cur.item.id)
            });
            let previously_router_owned = prior_placed
                .as_ref()
                .is_some_and(|prior| matches!(prior.placed_by, PlacedBy::Router { .. }));
            if currently_router_owned && !previously_router_owned {
                protected_orders.push(order);
                continue;
            }
            match prior_placed {
                Some(placed) => {
                    self.items.insert(order, placed);
                }
                None => {
                    self.items.remove(&order);
                }
            }
        }

        for (correlation, prior_order) in undo.correlations {
            let points_to_protected = self
                .order_by_correlation
                .get(&correlation)
                .is_some_and(|order| protected_orders.contains(order));
            if points_to_protected && prior_order.is_none() {
                continue;
            }
            match prior_order {
                Some(order) => {
                    self.order_by_correlation.insert(correlation, order);
                }
                None => {
                    self.order_by_correlation.remove(&correlation);
                }
            }
        }

        for key in undo.added_named_ids {
            if let Some(id) = self.named_ids.get(&key)
                && self.item_id_still_referenced(id)
            {
                continue;
            }
            self.named_ids.remove(&key);
        }

        for (key, prior_id) in undo.local_ids {
            match prior_id {
                Some(id) => {
                    self.local_ids.insert(key, id);
                }
                None => {
                    if let Some(id) = self.local_ids.get(&key)
                        && self.item_id_still_referenced(id)
                    {
                        continue;
                    }
                    self.local_ids.remove(&key);
                }
            }
        }

        // Restore awaited Router echoes whose target item is still an unbound Router message.
        let restorable: Vec<AwaitedEcho> = undo
            .removed_echoes
            .into_iter()
            .filter(|echo| {
                self.items.get(&echo.order).is_some_and(|placed| {
                    matches!(placed.placed_by, PlacedBy::Router { echo: None })
                })
            })
            .collect();
        self.router_echoes.restore_ordered(restorable);
    }

    fn item_id_still_referenced(&self, id: &ItemId) -> bool {
        self.log_record.is_adopted_by_router(id)
            || self.items.values().any(|placed| placed.item.id == *id)
    }
}
