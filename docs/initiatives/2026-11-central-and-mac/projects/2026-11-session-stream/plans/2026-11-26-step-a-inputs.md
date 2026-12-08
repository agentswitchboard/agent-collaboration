# Step A · inputs gathered before the design is written

Kept by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), started 26 November 2026, 18:48 EST. **A working list, not a design.** Step A is the typed item inside the whole reading contract, published through the read slice (`../../2026-11-mac-side/del-11-read-slice.html`). Its consumer is the TUI's agent (codex-local `01a1fb65-d56d-7e63-b2df-2ead9db047a2`), in the thread "Phase 1 schema and Phase 2A handoff" (`01a20668-48b5-7fe3-a0fa-1f68cede7974`).

## What the design has to settle

1. **The item.** A tool call's action, and its result or its failure, each "when reported", with success and failure as different shapes and "not reported" as a state. A file action's path; a shell action's command and output or a reference to it. Thinking, a plan's entries, usage.
2. **An item's place.** A place in the transcript that does not move when the item is updated. Today the hub sorts by the last event's sequence (`switchboard-session-events/src/provider_session_event_hub.rs:92-98`).
3. **Grouping.** One Router turn can hold several steps. Items belong to a turn and, where the agent says so, to a step; or the consumer gets a rule to group them.
4. **The ids of a turn, an item and a call**, held by the read slice "until it is decided who makes each".
5. **A kind the client does not know.** Today's enum has a named `Unknown` variant and no way through for a new tag. The published version needs one rule: the producer falls back, the decoder accepts, or the version is refused.
6. **Busy and idle.** The fact a client's own state follows; the pinned client listens for the start and end of work.
7. **Pending requests at the cut**: none, not available, one this session is asked to decide, "this session is itself waiting".
8. **The session's name** in every shape: `workspace_ids::SessionRef { machine_id, session_id }`.

## The examples the consumer needs on day one

The table "The examples step A publishes on its first day" on `../where-we-are-going.html`, plus three details the consumer asked to be carried in full on the read slice's page (its post `01a21a41-9a9c-79cd-ad3e-48bf9699ee03`):

1. An explicit load followed by a question about that load under the same operation id, for a pending and for an uncertain result.
2. A reply for a different, valid target is rejected.
3. A notification and the final result overlapping; frame numbers starting again on a new watch; exact positions above JavaScript's safe integer limit.

## Evidence in hand

- `../evidence/2026-11-26-phase-2-client-needs-from-the-tui-agent.md`, `…-api-and-command-crosswalk-from-the-tui-agent.md`, `…-consumer-review-of-the-draft.md`: what the client reads, per part, with OpenCode source lines. Not checked by me in OpenCode's code.
- ACP's pinned schema (`agent-client-protocol-schema` 1.9.1, `src/v1/tool_call.rs`): `ToolCall` has `title`, `name`, `kind`, `status`, `content` (text, diff, terminal), `locations`, `raw_input`, `raw_output`. Read by me.
- The Router's two projections that drop the detail: `acp-client-runtime/src/provider_item_projection.rs:355, 383`. Read by me.
- Built types of the read slice at main `f12b3f853`: `workspace-ids`, `switchboard-session-calls`, `switchboard-session-payloads`. Read by me.

## Still out

- The reader's table (codex-local `01a21354-f3b3-7b62-b539-88d589422092`): what Codex sends for the same things, and what Claude Code and Cursor actually send where fixtures show it. Brief: `2026-11-26-what-a-client-needs-evidence-brief.md`.

## For the export piece · from the consumer, 21:11 EST 26 November

The TUI's Lead verified pull request 458 at `0e506e12b` (its post `01a21ac4-ccf3-7f64-9873-428bf7b5345b`): the item shapes, decimal-text u64 and null-in, omit-out fit its client. It will pin the complete export before regenerating. One request, accepted:

1. **The export must carry the validation rules, not only the types.** Today the derived schema says "string" for an order, a count, a money amount and an identifier; the rules live in Rust readers. The generated schema, or metadata the producer owns beside it, must state: the decimal grammar and its range for u64 text; the identifier's byte limit and no control characters; the money grammar; that a line range's two numbers are at least 1; and that a detail may be omitted, with `null` read as omitted. So the rules stay in the Router and are not copied by hand into the client.
2. **Examples to add:** `"0"` and the largest u64, a leading zero and an overflow refused; an identifier at the byte limit and one over it by multibyte characters, and one with a control character; `"0.0100"` kept and invalid money text refused; a zero in a line range refused; a detail omitted, `null` and empty.
3. **One more example:** a raw input whose JSON has numeric keys named `sequence` and `epoch`. Its old fixture converted numbers by key name at any depth; this example catches that carrying over. `RawInput.value` stays opaque on its side.

## For the export piece · one addition to the merged item, 26 November 21:39 EST

From the consumer's read of the tables page (`evidence/2026-11-26-consumer-review-of-the-tables.md`): OpenCode's tool and assistant messages need a creation time, and the merged `Item` has none. Decided by me (not stored anywhere yet, one consumer, before any export): **the item gains the time the Router first saw it**, set once by the event worker and never changed by an update. Name and wire form to be fixed in the export piece: milliseconds since the epoch fit a JSON number safely, so it is a number, not decimal text. The kept view stores the same value (`first_seen_at_ms`).

Also for step D's proof, from the same read: a fresh watch read in pages after a restart, an item updated between two pages, then the exact cut, then one live change; and an old place must never be accepted against a rebuilt view whose history number was used before.
