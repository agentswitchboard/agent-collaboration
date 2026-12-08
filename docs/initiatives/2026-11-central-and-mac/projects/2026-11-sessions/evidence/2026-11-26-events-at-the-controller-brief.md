# Brief · every event the Router receives from an agent, as it arrives

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 26 November 2026. Duty: bounded evidence gathering, read-only. Third in the series after the history inventory and the session-life reading.

## Why

The owner chose today that the Router keeps an append-only log of each session it runs: one record per event, written as a small envelope of ours around the agent's own message, with the text pieces joined once per tick. Before I draw the envelope I need the ground truth of what arrives: every kind of frame, which ids it carries, whether it is a piece or a whole, and how big and how frequent it is. Design page for context (do not review it): `projects/2026-11-sessions/session-storage-layouts.html` in this design tree.

## Pin

Product `origin/main` at `e4708e9098ec34c32dbfc1fb39f4b7a98ce9f25b`. Read with `git show` and `git grep` on that commit from your own worktree. No build, no run.

## What to return

1. **Every inbound frame kind, per protocol.** For ACP (Claude Code and Cursor): each `session/update` variant, each request the agent sends (permission, and any others), responses to our requests that carry content, and each vendor extension the code recognises (`_auth/status_update`, Cursor's `cursor/create_plan` and `cursor/update_todos`, anything else). For Codex's app-server protocol: each notification and item kind the Router receives on the native path. For each kind, one row: its name on the wire; the ids it carries (session, turn, item or tool call, message, request); whether it is a piece to be appended, a whole that replaces, or a one-off fact; and where in our code it is first decoded (file and line).
2. **Which ids exist on the wire and which the Router makes up.** For turns, inputs, items, messages, tool calls and requests: who mints the id (agent or Router), where, and whether the same thing keeps the same id for its whole life.
3. **The one place every event passes.** The single function or channel through which every decoded agent event flows before anything else sees it, for ACP and for Codex, at this pin. If there is no single place, list the places. This is where an append would be attached.
4. **What the Router knows that the agent's frame does not carry.** Each fact the Router adds: who sent an input, the operation id, the turn id it minted, the run and generation, an approval's decision, a state or settings change. Where each is produced.
5. **Sizes and rates, from what is in the repository.** Use the recorded exchanges and fixtures under `verification/` and the tests' canned frames: the byte size of typical frames of each kind, how many `agent_message_chunk` frames a typical reply is split into, the size of a tool call and its update, the largest frame you can find. Say plainly that these are fixtures, not live measurements, and name each file you measured.
6. **What is done to a frame today between arrival and publication**, in order: decode, validate, project into an item, copy, publish. Name each copy of the text (for example the item clone on every chunk in `provider_item_projection.rs`) so the cost of today's path is visible.
7. **Frames that are dropped, cut or rewritten today**, with the condition for each: unknown kinds, malformed known kinds, the 1 MiB item bound, anything else.

Label every claim: read in source, with file and line at the pin; inferred; or not found, with the search you ran.

## Boundaries

Read-only. One output file in your own worktree: `tmp/2026-11-26-session-history/events-at-the-controller.md` (five-line summary first, then the seven sections, then "not found"). Do not read anything under the home folder's `.codex*` or `.codex-router*` directories or any session transcript; the fixtures in the repository are the only frames you may measure. No credentials; no model calls beyond your own session. Then one message to me with the five-line summary and the path.
