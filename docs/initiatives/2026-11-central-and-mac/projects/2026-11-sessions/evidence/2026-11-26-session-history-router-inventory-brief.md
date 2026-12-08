# Evidence brief · how a session's history works in the Router today, for every agent

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 26 November 2026, 06:12 EST. Read only. The owner asked, after seeing that the Router rebuilds an ACP session's history from the agent's replay on every restore: "this all seems not thought through… what are the states and API, who is doing this, what events are stored, why the Router cares and what it serves, why it needs turns", for **every agent: Claude Code, Codex, and the ACP agents (Cursor, Antigravity)**. I am writing him one page with diagrams. I read the core myself; you fill the table so nothing is missed.

Read `origin/main` of `agentswitchboard/agent-collaboration` at `e4708e9098ec34c32dbfc1fb39f4b7a98ce9f25b` (`git fetch origin main`; read with `git show origin/main:<path>` and `git grep … origin/main`; do not switch your worktree). Do not read anything under home `.codex*` or `.codex-router*`, and no session transcripts.

## What I already read (check me)

- `crates/session-event-model/src/session_event.rs`: the twelve `SessionEvent` variants.
- `crates/switchboard-session-events`: "in-memory publication, inventory metadata, and replay"; no file or database write found; `reset_after_projection_rejection` clears everything and emits `ResyncRequired`.
- `crates/acp-client-runtime/src/owner_session_replay.rs`: on an ACP load the Router rebuilds history from the agent's replayed `session/update` frames; a turn begins at a user message chunk after agent output; turn ids and input ids are freshly generated; an unknown kind is kept as an unknown item; a known kind that fails to decode is logged and dropped.
- No `.sql` file names `turn_id` or `input_id`.

## Fill this, one column per harness kind

Columns: **Codex (app-server)** · **Claude Code (ACP today)** · **Cursor (ACP)**. Say in one line each what exists for **Claude through its SDK** and **Antigravity** (planned, not built: confirm from source).

| Row | What I need, with file and line |
| --- | --- |
| 1 · Live events | Where each `SessionEvent` variant is produced while a session is running. Which component translates the agent's own messages into them |
| 2 · Turns | Who decides a turn has started and ended; who makes `turn_id`, `input_id`, item ids; whether the agent supplies any of them; whether they are the same after a restore, an unload, a Router restart |
| 3 · What is kept | In memory: what the hub retains per session (every event? the latest per item? a cap?), and exactly when it is cleared. On disk or in SQLite: every table, column or file that holds anything about a session's events, items, turns, inputs or history (name them; say what does **not** exist) |
| 4 · Restore | What is replayed, from where, and how the Router's copy is rebuilt. For Codex: does the Router read Codex's history at all, and through which call |
| 5 · States | The hub's `SessionState` values and what moves between them; `replay_epoch` and `ResyncRequired`: what each means to a reader |
| 6 · Readers | **Every** public call that returns history or events: MCP tools, the app-server-shaped native methods (for example `thread/read` with turns), the ACP-facing session route, the command-line programs, the terminal client's entry. For each: snapshot, stream or both; sequence numbers; what it does on resync |
| 7 · Who uses turn and input ids | Every consumer: steer, interrupt, message delivery and custody records, notices, approvals, operations, the journal. For each, whether it needs the id only while the turn runs or afterwards too |
| 8 · Why the Router has its own event model | Any doc comment, architecture doc (`docs/architecture/` on main) or design record that says why the Router translates each agent's messages into one model, and what that model is for |

## The owner's designs

Search the design tree `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs` (and `docs/architecture` on main) for where session events, history, replay, turns or "watch a session" are specified. Quote the sentences with file paths; mark which are the owner's own words (records with `owner-words` or a quoted excerpt) and which are an agent's. Say plainly if no design covers session history.

## Output

One file, `session-history-router-inventory.md`, in your worktree's `tmp/2026-11-26-session-history/`. Lead with five lines: who owns the history for each harness kind; what the Router keeps; what it rebuilds and when; who reads it; what nobody designed. Then the table. Label each claim: read in source (file:line), inferred, or not found (say where you looked). Then one message to me with the path.
