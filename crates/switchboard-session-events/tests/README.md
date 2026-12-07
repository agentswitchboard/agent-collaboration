# Session events tests

Colocated unit tests cover publication and replay, owner inbox ordering and
refusal, inventory metadata, the event hub's node-tap records, and the typed
item view (first places, groups, families and the last size guard, including
V13 through the real inbox worker). They run with the crate's default features.

`tests/integration` (target `integration`) drives a real hub, its real store and
its owner inbox worker through the public API with owner batches in commit order:

- `reload_item_identity`: V15, item ids across a close and a load (R25).
- `v19_stamped_item_bounds`: V19 at the hub, items at their caps fitting once
  stamped, and the oversized notice at an item's place (R32, D47).
