# Evidence brief · step B: where tool detail is dropped today, who reads the internal item, and where the typed item could be made

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 22:54 EST. Deliverable: session-stream DEL-12 (step B). This is reading for a design the Lead will write. Nothing is built from this brief.

## Why

Step A's typed item is on main (`crates/switchboard-session-payloads`, pull request 458). Step B must make each agent fill it: a tool call's input, output, change and files reach the item (rule R28), an item keeps the place it was first given (R24), and its id means the same item (R25). Today the Router's internal item is `SessionItem { item_id, kind, text }` (`crates/session-event-model/src/session_event.rs`), and the ACP projection drops everything else before anything is published. I have read that type and the earlier evidence (`../evidence/2026-11-26-what-a-client-needs-and-what-each-agent-sends.md`, sections 3 to 5); read it first and do not repeat it. What it does not answer is below.

The design question this feeds: **does the internal item grow the detail, or is the typed item made beside it, and in which crate.** I need the facts that decide it, including the dependency rules, before I draw anything. Last time I ruled on a dependency without opening the policy; part 6 exists so that cannot happen again.

## Role

You read source at `origin/main` (`30b86473548bf9a01ab744a0e1a089439467cf0d`) and report with file and line. No product changes, no builds, no tests, no agents, no Router, no model traffic. No Python. One Markdown file under `tmp/2026-11-26-step-b-evidence/` in your worktree. Where an agent's own source is open and checked out under `~/code/opensource/`, read it there and name the commit; where it is not, say "not established" and what would establish it.

## Part 1 · Every reader and writer of the internal item

For `SessionEvent::ItemStarted`, `ItemUpdated`, `ItemCompleted`, `SessionItem` and `SessionItemKind`: every product use (not tests), as a table: crate, file and line, whether it **makes**, **keeps**, **sends over a wire**, **stores on disk** or **draws** the item, and to whom. Then:

- every tracked schema, snapshot or generated type that contains `SessionItem` (path, and the test that pins it);
- which of those leave this repository (a client, the MCP, the command line, another repository's generator), and which are internal only;
- whether any stored row or file holds a serialized `SessionItem` or `SessionEvent` today.

## Part 2 · What the ACP projection has in its hand, and where it lets go

In `crates/acp-client-runtime/src/provider_item_projection.rs` and what calls it: at a tool call's first report and at each update, list each field the ACP library gives (the id, title, kind, status, content entries by variant, locations, raw input, raw output, any name or metadata) and the line where it is used or dropped. Say for each whether an update that omits a field keeps the earlier value.

For a **shell command** and a **file edit**, for Claude and for Cursor separately: where the command text, the working folder, the output, the exit code, the path and the change actually arrive (which field, what shape), from the fixtures in `verification/fixtures/` and from an open adapter's source where there is one. "Not established" is an answer.

Sizes: every bound applied to item text today, and whether anything bounds a raw output before it is dropped.

## Part 3 · Memory, order and the group

In `crates/switchboard-session-events` (the hub) and whatever holds the items a snapshot or replay returns: the structure that holds them, what decides their order, and the line that makes an updated item move (check V13 says today's build "orders items by their last change"; show it or correct it). What a late joiner or a replay receives, in what order.

The turn and the group: where a turn id is in hand when an item starts; whether anything today groups an assistant's items within a turn; whether two assistant messages in one turn are told apart.

## Part 4 · Ids

Where an item id is the agent's and where the Router makes one (line by line, per item kind). Whether an agent's tool call id can collide with a message id in the same session. What happens to ids on a load or a replay today.

## Part 5 · Codex

Whether a Codex session's items pass through `SessionEvent` at all, or reach a client by another path (the native relay). File and line for each path, and what a client attached to a Codex session receives for a shell command today.

## Part 6 · The dependency rules, quoted

From `crates/workspace-architecture-check/tests/integration/` (the policy is under `tests/`, not `src/`): the exact entries, quoted with file and line, that govern `switchboard-session-payloads`, `switchboard-session-calls`, `session-event-model`, `switchboard-session-events`, `acp-client-runtime`, `acp-provider-adapters`, `collaboration-runtime`, `provider-session-machines`, `switchboard-harness-contracts` and `codex-router-host`. Then one table: for each of those crates, **may it depend on `switchboard-session-payloads` under the policy as written today** (yes, no, or not governed), and does it today. And the reverse: what `switchboard-session-payloads` may depend on.

## Checks before you send

1. Three rows of part 1 found again by a plain text search.
2. The line you cite for "an updated item moves" (part 3) read in its surrounding function, with the function's name.
3. Every "not established" says what you searched and where.

One message to the Lead with the file's path, and in the message itself: the count of product readers in part 1, how many of them leave the repository, and the answer to part 6's table in one line per crate.
