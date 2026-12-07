# Session events tests

Colocated unit tests cover publication and replay, owner inbox ordering and
refusal, inventory metadata, the event hub's node-tap records, durable
publication through the session log, the session-log writer's grouping,
readiness and health, and the draft-journal writer's interval saves. They run
with the crate's default features.

## `integration` (`tests/integration/main.rs`)

The session-log writer's public API against real SQLite files:

- `v25_writer_faults`: V25's writer half. A lock held by another connection,
  a size-capped full store and a file that is not a database. Recording falls
  behind with its reason, nothing is confirmed or numbered early, earlier
  events stay readable, and nothing is deleted or replaced.
