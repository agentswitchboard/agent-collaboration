# Review brief · the session stream, second version

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 26 November 2026, 16:09 EST.

Your first review (`../evidence/2026-11-26-design-review-1.md`, 18 findings) was accepted in substance. The set is rewritten. Read-only, as before. This is the correction review: say for each of your 18 findings whether it is answered, and report anything in the second version that would make a builder invent an owner, an interface, a state or a failure rule. Do not re-open what you already accepted; do not hold anything back for another round.

## What changed, by finding

| Your finding | What the second version does |
| --- | --- |
| 1 · told done without the log | The rule is withdrawn. R9 now says the log is flushed at a boundary and no caller waits; R11 extends to the live view; D7 says why and names what it costs. The log settles no operation (D9; program design, "What is deliberately not done"). A9 is marked refuted |
| 2 · full inbox and timed-out append differ | The inbox task takes under its lock, writes outside it, applies under it with the controller checked again (M4; program design, "The inbox task, with a log", with its state picture and rules). A late write is applied in order; a replaced controller's batch is answered superseded and its records stay. Holes: every `Rebase`, the first write after a failure, and at start (M6, with a table of who notices and what "since" is) |
| 3 · a number missing or reused | A number is given only when the write returned. A failed write is cut back; a failed cut-back stops writing until restart. Saved means whole lines. A loss of power can reuse numbers: R2 and R10 say so, and a place is a number and a time, with "place lost" (R16, `ReadRefusal::PlaceLost`). A damaged end is set aside and a new file starts with a hole |
| 4 · the one-line payload edit | The payload is now an enum: the message as its own fact, then the events (D5, M2, M3; program design, "The types", with the list of what else changes and a table of cases: zero events, several events, refused, controller-made events, replay, the separate control facts) |
| 5 · the controller cannot record the outgoing message | Withdrawn. "To the agent" is the Router's own typed content, made from the input the state machine already publishes, and "sent" is defined (R5, M12). The sender is not in the machine's input today: A11, and a `gap` in the trace table. A2 is marked refuted |
| 6 · the decoder cannot start at a turn | No decoder at read. What was shown is stored in the record, text as what was added (D6, M9, `Shown`); a later reader is given it (R18). Ids are made once and read back |
| 7 · replay's control effects | The restore lifecycle is unchanged. Only the inbox task's handling of a load's batch changes (M7; program design, "Reading") |
| 8 · resuming a multi-event feed | A record's events are delivered together or not at all; a record that shows nothing is still delivered; `FollowStart` carries the refusals; the cut is taken inside the inbox task between two batches (program design, "The two read calls") |
| 9 · the live-control readers | Nothing is removed. Memory and `attach` stay; `page` and `follow` are added beside them in the third deliverable (D11, M8, M10) |
| 10 · method, fidelity, inclusion | R1 is a catalogue with what is not recorded. The record keeps the method. `AgentMessage` is defined as equal as a JSON value, on one line. The specification's "what this does not promise" says not the exact bytes |
| 11 · providers and access | Claude Code and Cursor first; Codex when behind the harness contract (A3, DEL-09). A4 is reworded: the calls are open to exactly who can attach today and send events, never raw messages |
| 12 · identity and dependencies | E1 names all three parts of the address. The records crate's allowed edges are the three crates that declare the types it names. The folder is a hash of the whole address, checked against the first record. Internal subagents: said under the entity table |
| 13 · the summary | A table binds each thing in memory to its source, loaded and after a restart. V6 compares with a hand-written list |
| 14 · the choices | D2 has a fourth option (message and shown, recommended). Each choice says what changes under each other answer |
| 15 · the deliverables | Re-cut as three slices that run: write the log; read the past from the log; read by number. Types are the first commit of the first, with golden lines. The hour's measurement is a task. Codex is DEL-09 |
| 16 · the verification oracles | Every check rewritten against an independent reference; each names a wrong build. V9's claim is reduced to the build |
| 17 · the diagrams | Overview with the interface, the daemon and the gateway; today's path with the separate facts noted in its table; the proposed path without a client reading the file; the inbox task's states; the rebuild; the follow with its cut; the barrier picture for V3 and V4; a layout picture in D3; the same record three ways in D4 |
| 18 · the words | A table of words at the top of the specification and of the program design |

## What to read

The five pages and the typed records in `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-session-stream/` at the design tree's current commit, and the product code at `0029bdf5b6d152e495905376056bffca510e6292` as before.

## Check in particular

1. The three-step inbox task: is there an order of events in which memory and the file disagree about order, a batch from a replaced controller reaches memory, or a hole is owed and never written?
2. The message fact: follow one ACP message through `deliver_update`, `flush_facts`, the Host's mapping, `observe_stream`, the publication fact and the inbox. Is anything that must change missing from the list on the program design page? Does a message fact for a turn the controller refuses leave its events orphaned or recorded?
3. Storing text as what was added: where does the inbox task get the item's previous text when memory was just rebuilt, when the controller was replaced, after a `Rebase`?
4. Refilling memory from a log at load: does it disagree with anything the restore's own steps put in memory (settings, requests waiting, the replay boundary, the epoch readers rely on)?
5. The three deliverables: can each be built and run without the next?

## What you return

One file, `tmp/2026-11-26-session-stream-design-review/review-2.md` in your worktree: first a table of your 18 findings with answered, partly or not; then new findings, numbered, each with what is wrong, where, the evidence and what would make it right. Then one message to the Lead: `READY` or `NOT READY`, the path and the counts.
