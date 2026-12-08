# Evidence brief · what a client needs to draw a session, and what each agent kind supplies

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 18:02 EST.

**Why.** The owner read the session stream design and said clients usually need to show tool calls, and that what a client receives "depends on the AgentStudio TUI and the schema we gave". The Router's own item for a tool call is an id, a kind, a status and a title (`crates/session-event-model/src/session_event.rs`, `SessionItem`), and an ACP client of the Router receives the same (`crates/collaboration-runtime/src/provider_acp_event_projection.rs:144-149`). The design assumed that was enough for a first build. We do not know properly what is needed. This brief collects it.

Collect and table what the sources say. Do not judge, do not propose a type or a format. Reading only: no build, no test, no edit, no Router, in any repository. Every cell cites file and line. Where you could not find something, say where you looked. Nothing under a home `.codex*` or `.codex-router*` folder. Your earlier reading, `../../2026-11-sessions/evidence/` "every event the Router receives from an agent", is yours to reuse; say which rows you reused and re-check their lines at main.

## Where to read

1. **The terminal client**, read-only: `/Users/shravansunder/code/projects/agentswitchboard-tui` (its design under `docs/`: `docs/wip/2026-11-20-phase-2-tui/`, `docs/specs/2026-11-agentstudio-tui/`, `docs/projects/2026-11-agentstudio-tui/`; its code; the vendored OpenCode under `vendors/opencode`), and the daemon and gateway work in `/Users/shravansunder/code/projects/agentstudio.feat-daemon` if the client's design points there. Another Lead owns those; change nothing and write nothing there.
2. **The Router** at main `d6de818961f006b9db999f24df5b15132d297994`: `crates/session-event-model`, `crates/acp-client-runtime/src/provider_item_projection.rs` and `owner_wire/owner_session_stream.rs`, `crates/collaboration-runtime/src/provider_acp_event_projection.rs`, the Codex side (`crates/codex-native-integration`, `crates/vendor-protocol`), and the published schema of the session types.
3. **The ACP library's schema** the Router pins (`agent-client-protocol-schema` 1.9.1 in the cargo registry): `ToolCall`, `ToolCallUpdate`, `ToolCallContent`, plan, usage and thought updates.

## Tables

1. **What the terminal client draws.** One row per thing it draws for a session: a user message, an agent message, a thought, a tool call (one row per kind of tool it draws differently: a shell command, a file edit with its diff, a file read, a search, a fetch, a sub-agent, anything else), a plan or to-do list, usage, an approval request, a question, a session's state, an error. For each: the type and fields its code or its vendored client reads to draw it (file and line), which fields it cannot draw without, and which only add detail.
2. **"The schema we gave."** Every place the terminal client's design or code names, copies or imports a schema or types of the Router for a session's events or history: what it is, where it came from (a file of the Router, a generated schema, a page), its version or commit if stated, and what it says about tool calls. If you find none, say where you looked.
3. **What each agent kind sends for the same things.** ACP (from the pinned schema, and what Claude Code and Cursor actually send where the Router's fixtures or recorded samples show it), and Codex's app-server (from the Router's Codex integration). One row per thing of table 1: the message or update and its fields, with the source.
4. **What the Router keeps and what it drops.** For each field of table 3: is it in the Router's `SessionEvent` today; if not, the function and line where it is dropped; and whether anything else in the Router holds it (an approval's subject, a debug record).
5. **Side by side.** One row per thing of table 1: needed by the client (from 1) · sent by ACP · sent by Codex · in the Router's event today. No conclusion column.
6. **How the terminal client gets a session today, and how its design says it will**: through which way into the Router (its ACP face, MCP tools, another), with file and line, and whether any path it uses or plans carries tool detail that does not pass through the Router's events.

## What you return

One file, `tmp/2026-11-26-what-a-client-needs/what-a-client-needs.md` in your worktree, then one message to the Lead with its path and, in three lines: what a tool call needs to be drawn, what the Router's event carries of that, and what "the schema we gave" turned out to be.
