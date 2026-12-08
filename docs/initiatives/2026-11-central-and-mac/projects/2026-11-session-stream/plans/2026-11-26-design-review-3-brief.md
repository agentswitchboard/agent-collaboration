# Review brief · the session stream, third version

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 26 November 2026, 16:28 EST.

Your second review (`../evidence/2026-11-26-design-review-2.md`: 5 answered, 13 partly, 12 new) was accepted. The Lead's reading of it: nearly every finding came from three additions (the agent's message carried through the controller, saving before showing, rebuilding live state from history). The third version removes all three instead of repairing them. Read-only, as before.

## The third version in one paragraph

The Router's memory is already one ordered stream per session: the inbox task accepts a batch whole or not at all, applies it and feeds clients. **The log is the journal of that memory.** After a batch is applied, its accepted facts are handed through a bounded queue to one log writer per session, which numbers and appends them. No harness, no part of the harness contract and nothing in the session's state machine changes; one arm of the Host's adapter keeps replayed events apart from live ones. The record holds an event as it was shown (text as what was added, against the writer's own copy of the last saved item). Every start of the Router writes a record under a new run id; a place is a number and a run. History is read back by a function that builds events and items only and never uses the live path. The read calls by number are specified at rule level and their path through the interface is explicitly not designed yet.

## Your twelve findings, and what became of each

| Your finding | In the third version |
| --- | --- |
| 1 · a message and its events as one unit | Removed. No message fact. Keeping the agent's message is a later deliverable (DEL-10) and an option of the owner's choice D2, which says what it needs |
| 2 · Shown in the file for a batch memory rejects | Cannot happen: only accepted facts are handed over, after the apply |
| 3 · live-view progress under a stalled append | The inbox task never waits: a bounded queue to the writer; overflow is a gap. `attach` gives unnumbered live events; `follow` gives only saved records. R8, R11, R19 reworded |
| 4 · Rebase and owed holes | Every accepted re-read is recorded as itself. Every start of a run is recorded, unconditionally. A failed append or a full queue owes a "not saved" record. R6 is narrowed to exactly these |
| 5 · authoritative prefix and position | Every whole line was accepted and shown, so every whole line is trusted. A run id in the envelope; a place is number and run. A damaged end starts a new log at number 1. `last` is optional |
| 6 · text deltas without a base | The writer compares against its own copy of the last saved item, stores added text only when nothing else changed, and stores the whole event after any gap or start |
| 7 · reconstruction overwriting live state | Only events and items are rebuilt, by a function that does not use the live path. When and how it is put in place is a table on the program design page |
| 8 · the outbound record | Removed as a kind. The prompt is in the stream as the item the Router shows for it; the sender is not recorded (A11) |
| 9 · the reader interface | Kept at rule level; `FollowItem::Failed`, optional places and page edges added; the path through the interface is marked as a gap in the trace table and as a task of DEL-03 |
| 10 · the list after a restart | Unchanged from today, and said so |
| 11 · the first slice depending on the second | DEL-01 leaves a load exactly as today and only skips replayed facts in the file. DEL-02 changes the replay boundary |
| 12 · verification interleavings | Checks rewritten for the simpler design |

## What to answer

1. **Can DEL-01 be built as written?** Walk the hand-over: `apply_one`, `apply_publication`, `apply_owner_facts`, `rebase_owner_projection` at `0029bdf5b`. Is there an accepted fact the hand-over table does not cover, or one it would record that was not shown? Is anything shown to clients that is not an accepted fact (for example the resync control event)? Can the writer's queue reorder or duplicate? Is the one adapter arm really the only change outside the session-events crate?
2. **Can DEL-02 be built as written?** The first-read rule (read outside any lock, put in place only if still empty) and the load rule (the replay boundary keeps events and items, drops replayed events). Name any state the boundary or a re-read resets that these rules contradict, and any reader that would see a wrong epoch, number or snapshot.
3. **Text as what was added:** any order of events in which reading the file back gives a text that was never shown.
4. **Anything else** that would make a builder of DEL-01 or DEL-02 invent an owner, an interface, a state or a failure rule. DEL-03 is knowingly not build-ready; say only whether its rules contradict the first two.
5. **The owner-facing pages:** is what the smaller design gives up said plainly enough (no agent messages, saved after shown, no sender, Codex later)?

## What you return

One file, `tmp/2026-11-26-session-stream-design-review/review-3.md` in your worktree: your twelve findings with answered, partly or not; then new findings, numbered, most consequential first. Then one message to the Lead: `READY` or `NOT READY` for DEL-01 and for DEL-02 separately, the path and the counts.
