# Requirements: retire session-registry.sqlite

Lead: 🦁 CLI+MCP Lead (claude-local `2352c15e`). Status: owner-decided; design for review.

## Why

The Router keeps two session databases in `agent-communication/`. The owner asked why there are two and whether all of it is worth storing. The answer was that `provider-operations.sqlite` does load-bearing work. `session-registry.sqlite` keeps two months of Codex lifecycle history and an address book that duplicates Codex's own catalog. Only inspection tools read that history.

Owner decision, 2026-11-15, verbatim: "ok only keep provider-operations and then the second one only keep usefusl stuff an dmvoe it  dont make it a chigan cache of stuff.  we have ui tabases for that"

Lead A (central sequencing, push `01a1df06-1b31`) confirmed that no central, Fleet or cutover plan depends on the registry's journal, its sequence numbers or its address book.

## For whom

- The owner: no session database holding history nobody reads.
- Router readers that act on Codex thread changes: held-mail delivery and the scheduler. They must behave exactly as they do today.
- Agents and operators who called `journal_read`, `journal_status`, `addresses_list` or the CLI `journal` and `addresses` commands. Those inspection surfaces go away.

## Needs

- **U1. Retire the registry.** `session-registry.sqlite` is no longer opened, written or created. `provider-operations.sqlite` keeps its own job, provider operations and the provider session records, unchanged. Owner, 2026-11-15 page review via Lead A (push `01a1df28-d56e`): "no providers database is diffrent from our core database"; core Mac state goes to a separate `machine_local.sqlite` that Lead A owns.
- **U2. Keep only useful state.** Nothing moves into `provider-operations.sqlite` unless a product path reads it. Codex catalog facts and lifecycle history are not copied; Codex's own `state_5.sqlite` and the native backend remain their owners.
- **U3. No behavior change for readers.** Mail held for an unloaded Codex thread is still delivered when that thread loads, with no timer polling, including a load that happens during a presence check. The scheduler still wakes when a native turn completes. Observation-gap retries keep their backoff.
- **U4. Retire the history inspection surface.** The MCP tools and CLI commands that exist only to read the retained history are removed, with their client methods and protocol types.

## Boundary

- In: the registry store, its writers and readers, the inspection tools and commands, their protocol types, tests, docs and verification readers.
- Out: `provider-operations.sqlite`'s schema (no new tables or columns); held-mail, automation and interaction storage; Codex's own catalog; the UI databases; `machine_local.sqlite` and its tables (outbox, push record, delivery retries), which Lead A builds. Nothing from the registry needs to move there either: no retired fact has a product consumer.
- Non-goals: a new live inspection tool; changing held-mail or scheduler policy; persisting any lifecycle state.
