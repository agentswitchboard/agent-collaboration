# Session events tests

Colocated unit tests cover publication and replay, owner inbox ordering and
refusal, inventory metadata, the event hub's node-tap records, the typed item
view (first places, groups, families and the last size guard, including V13
through the real inbox worker), durable publication through the session log
(facts the log refuses reach no reader and are never reported applied; a
Central registration already in the provider store before a session's first
lasting save is bound on its header in that save's own commit, read back while
the writer is held just after the commit, whether or not the publisher had found
it before, and it survives a crash at that point and a reopen with startup
repair; a workspace-scoped search then finds the session only from its
workspace; saves that look the registration up first still reach the log in the
owner's order, and count as the session's unanswered work from publication: a
lookup held past the recording budget holds the next turn until the save
commits, and a publication cancelled before its save leaves no work behind), the
session-log writer's grouping, readiness and health, its settling of an
uncertain commit by exact event ids, and the draft-journal writer's interval
saves, including a late answer for a replaced history that must not touch the
new history's text, and a journal read back cut to the item limit after an
unconfirmed save, which is replaced whole (its original size and kept text
checked in SQLite), never appended to. They run with the crate's default
features.

The writer capture tests race two readers against queue and item saves.
A fixed ordering puts a capture ahead of a claim on the store lock. A
separate control shows how two independent reads can straddle that claim.

## `integration` (`tests/integration/main.rs`)

A real hub, its real store and its owner inbox worker through the public API
with owner batches in commit order, and the session-log writer's public API
against real SQLite files:

- `reload_item_identity`: V15, item ids across a close and a load (R25).
- `v19_stamped_item_bounds`: V19 at the hub, items at their caps fitting once
  stamped, and the oversized notice at an item's place (R32, D47).
- `v25_writer_faults`: V25's writer half. A lock held by another connection,
  a size-capped full store and a file that is not a database. Recording falls
  behind with its reason, nothing is confirmed or numbered early, earlier
  events stay readable, and nothing is deleted or replaced. A log the writer
  cannot read answers readers "unavailable", never an empty history, and the
  empty-success reader build fails. An idle writer behind a busy file recovers
  on its own once the lock is gone (its probe writes nothing), including after
  its last save had waited past the recording budget before failing busy: the
  next turn is then admitted, not refused as overdue. Overdue is only work a
  session still has waiting in the writer past the budget: a turn whose start
  and end waited past it holds the next turn while it waits, and once it is
  saved (both events and the `ended` turn read back directly) the idle session
  admits its next turn at once and 120 idle seconds later, with no other save.
  A forced save stalled past A19's allowance shows as behind while it is still
  stalled. A save that only waited in the queue is not stalled once its own
  force begins: a stall is measured from when the force began.

- `damaged_rows`: one damaged stored row costs its own session one save or its
  next turn. In a group that waits together the failing save leaves nothing
  behind, its header and registration included, and the others are saved once.
  A session whose waiting prompts a start could not pause starts no turn until
  the next start, whatever it saves meanwhile. A busy or full file still holds
  everyone, also beside a bad row.
- `damaged_groups_property`: drawn mixes of good and failing requests, with a
  reach count for each kind.

`hub_stand` is the shared fixture for the hub checks.

`v34_live_drafts` drives live message and tool output through two manual-clock
ticks, inspects SQLite row layouts, and reopens the unfinished log to check
startup repair. Task cancellation models the loss of unsaved text.
