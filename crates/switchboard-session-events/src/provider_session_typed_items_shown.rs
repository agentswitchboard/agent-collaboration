//! What readers of the typed view are shown: each item as its batch was applied (R47).
//!
//! The view's allocator gives an item its id, place and group when the owner's batch is staged,
//! before the batch is saved. Readers see the item only when the inbox applies that batch, by
//! installing exactly the staged change here, so the shown item is the saved one and a batch the
//! log did not save is never shown. A change the Router made itself, such as its own user
//! message, is installed at once. Each change carries the revision the allocator gave it; an
//! older change never overwrites a newer one already shown at the same place.

use std::collections::BTreeMap;

use session_event_model::ItemCorrelation;
use switchboard_session_payloads::Item;
use tokio::sync::broadcast;

use super::{TypedItemChange, TypedItemsAttachment, TypedItemsSnapshot};

/// One change the view's allocator made, with what the session log needs to know about it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StagedItemChange {
    /// Increases with every change the allocator makes, across the whole session.
    pub(crate) revision: u64,
    pub(crate) change: TypedItemChange,
    /// Who the item belongs to when the change was made.
    pub(crate) owner: StagedItemOwner,
}

/// Who an item belongs to, as the session log records it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum StagedItemOwner {
    /// The agent's own item, under its identity.
    Agent(ItemCorrelation),
    /// The Router's user message (B1); the command owner saves it, never the item adapter.
    Router,
}

/// The changes one owner fact staged, carried to the inbox inside its batch. Opaque outside
/// this crate: only the hub that staged them installs them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct StagedItemChanges {
    pub(crate) changes: Vec<StagedItemChange>,
}

struct ShownItem {
    item: Item,
    revision: u64,
    completed: bool,
}

/// The items readers are shown, in their fixed order, and the stream of shown changes.
pub(super) struct ShownItems {
    items: BTreeMap<u64, ShownItem>,
    sender: broadcast::Sender<TypedItemChange>,
    subscriber_capacity: usize,
}

impl ShownItems {
    #[cfg(feature = "test-support")]
    pub(super) fn subscriber_count(&self) -> usize {
        self.sender.receiver_count()
    }

    pub(super) fn new(subscriber_capacity: usize) -> Self {
        let subscriber_capacity = subscriber_capacity.max(1);
        Self {
            items: BTreeMap::new(),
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
                .map(|shown| shown.item.clone())
                .collect(),
        }
    }

    pub(super) fn attach(&self, replay_epoch: u64) -> TypedItemsAttachment {
        TypedItemsAttachment {
            snapshot: self.snapshot(replay_epoch),
            receiver: self.sender.subscribe(),
        }
    }

    /// Shows one change. A body is shown at its place unless a newer one is already shown
    /// there; the first body shown at a place reaches readers as its placement.
    pub(super) fn install(&mut self, staged: StagedItemChange) {
        let StagedItemChange {
            revision, change, ..
        } = staged;
        match change {
            TypedItemChange::Placed(item) | TypedItemChange::Updated(item) => {
                let order = item.order.get();
                match self.items.get_mut(&order) {
                    Some(shown) if shown.revision > revision => {}
                    Some(shown) => {
                        shown.item = item.clone();
                        shown.revision = revision;
                        self.send(TypedItemChange::Updated(item));
                    }
                    None => {
                        self.items.insert(
                            order,
                            ShownItem {
                                item: item.clone(),
                                revision,
                                completed: false,
                            },
                        );
                        self.send(TypedItemChange::Placed(item));
                    }
                }
            }
            TypedItemChange::Completed(id) => {
                if let Some(shown) = self
                    .items
                    .values_mut()
                    .find(|shown| shown.item.id == id && !shown.completed)
                {
                    shown.completed = true;
                    self.send(TypedItemChange::Completed(id));
                }
            }
            TypedItemChange::Reset { .. } => {}
        }
    }

    /// A new history number: readers attach again. With `replace_items` the shown items go.
    pub(super) fn reset(&mut self, replay_epoch: u64, replace_items: bool) {
        self.send(TypedItemChange::Reset { replay_epoch });
        self.sender = broadcast::channel(self.subscriber_capacity).0;
        if replace_items {
            self.items.clear();
        }
    }

    fn send(&self, change: TypedItemChange) {
        let _no_subscribers = self.sender.send(change);
    }
}
