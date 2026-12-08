# Brief · a session's whole life on the Mac, at main today

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 26 November 2026. Duty: bounded evidence gathering, read-only. You did the Router history inventory this morning; this is its companion.

## Why

The owner and I are designing the session store from first principles: one session entity with its own id and one declared state machine from "starting" to "ended", replacing two inherited tables (`provider_operations`, `provider_session_records`). Before I draw that machine I need exactly what the code does today, per agent kind, with every place a crash can leave a session half made. A reading of 24 November exists (`work-logs/2026-11-24/readings/session-life-mac-today.md` and `codex-session-step-zero.md` in this design tree) but the code has changed since: the separate start machine was deleted (pull request 439), and the harness contract's first part merged. Refresh it at the pin; say what changed.

## Pin

Product `origin/main` at `e4708e9098ec34c32dbfc1fb39f4b7a98ce9f25b`. Read with `git show` and `git grep` on that commit from your own worktree; do not switch branches. No build, no run.

## What to return, for Claude Code (ACP today), Cursor (ACP) and Codex (app-server), one column each

1. **Create.** Every step from the caller's request to "created" being answered, in order: what is written to disk (table, columns, in which transaction), what is sent to the agent, what is kept only in memory, and what the caller is told at each point. Mark each gap between two steps where a crash leaves something half done, and say what a restart finds and does about it today.
2. **Load and resume.** The same, for a saved session.
3. **Close, unload, and a session ending by itself** (agent exits, connection lost, Host restart). What changes on disk and in memory, and what a later caller is told.
4. **Every state a session can be in**, wherever it is held: the lifecycle machines in `provider-session-machines`, the hub's `SessionState`, the operation's stage/effect/reconciliation, anything else. For each: its states, what moves it, who writes it, whether it survives a Host restart. Say plainly where two of them describe the same fact.
5. **Identity.** Every id a session carries today (the address triple, the agent's own id, operation ids, run and attempt, generation, turn and input ids) and for each: who makes it, when, whether it is saved, and whether it can change during the session's life. Is there any path today where the agent's conversation id changes while the Router's session stays the same (a fork, a fresh conversation after a loss)?
6. **Parent and child.** How a session started by another session is recorded today (`created_by_json`, `approver_json`, anything else): what is saved, what can be asked later ("whose delegate is this", "which sessions did this one start"), and what is not answerable.
7. **What reads the two tables**, every reader of `provider_operations` and `provider_session_records` in production code: who, for what decision, and which columns. I need to know what a replacement must still answer.
8. **Central.** What the Mac does today about registering a session with central, if anything (the link call from piece 3 exists; I believe nothing calls it). Read, do not assume.

Label every claim: read in source, with file and line at the pin; inferred; or not found, with the search you ran. Where the 24 November reading is still right, say "unchanged since 24 November" and move on.

## Boundaries

Read-only. Write one file, in your own worktree: `tmp/2026-11-26-session-history/session-life-on-the-mac.md` (five-line summary first, then the eight sections, then "changed since 24 November", then "not found"). Do not read anything under the home folder's `.codex*` or `.codex-router*` directories or any session transcript; no credentials; no model calls beyond your own session. Then one message to me with the five-line summary and the path.
