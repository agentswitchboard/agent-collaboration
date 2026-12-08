# Reading brief · does the Router need its operations table at all?

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 27 November 2026, 05:51 EST. Reading for a storage question that is the owner's. Nothing is built or removed from this brief.

## Why

The owner read what `provider_operations` is for (one row per request made of a session, how far it got, so that after a crash or a lost reply the Router can say "nothing happened", "it happened" or "cannot tell") and said that the Router needing this at all "seems pedantic". He may be right. My hypothesis, which you are to test and not to confirm: after the change-over each of its jobs has another owner. A create is recorded by the session start record he decided on 22 November (an operation id, how many times the create was sent, a fingerprint of what was asked). A prompt that is a message goes through the message system's inbox and outbox, which have their own ids and receipts. An agent that dies with its connection (Claude and Cursor over ACP) cannot be asked afterwards, so "cannot tell" can never be settled for it; and the agent's own history, on the next load, shows whether a prompt arrived.

## Role

You read source at `origin/main` `874324e015fe7d3de16a137baea6ecee1f1ab760` and the design records named below, and report with file and line. No product changes, no builds, no tests, no agents, no Python. One Markdown file under `tmp/2026-11-27-operations-table/` in your worktree. Where the code and my hypothesis disagree, the code wins; say so first.

## What to find

1. **Every use of the table.** Each function of `crates/switchboard-session-store/src/provider_operation_store.rs` and `provider_uncertain_operations.rs`, and for each: every product caller (file and line), what the caller does with the answer, and which request kinds it is used for (create, load, resume, close, prompt, cancel).
2. **For each use, the failure it prevents, concretely:** the sequence of events (a lost reply, a crash at a named moment, a repeated request with the same id, two callers) in which removing it changes what a caller is told or what an agent does. Then: is that sequence reachable for an agent that dies with its connection; for Codex, whose app-server can outlive the Router's connection; and through which interface a caller can actually send the repeat (the MCP tools, the CLI, a delivered message).
3. **What settles a "cannot tell" today.** The code that moves a row from unresolved to confirmed or to "cannot be settled": what it asks the agent, for which request kinds, and what happens for an agent that is gone. How often can it settle anything for Claude or Cursor.
4. **Who would own each job after the change-over**, from the records, quoted: the session start record (`../../2026-11-mac-side/decision-session-start-record.html`, Mac side D39); the message contract's Mac half (`../../2026-11-messages/`, rules R1, R3, R4, and the custody port on main in `crates/switchboard-message-custody` and `crates/switchboard-message-system`); Central's request log. For each job of the table: already owned there, partly, or by nobody.
5. **What else leans on it.** `conversation_operation_show` and the other operation tools of the MCP and the CLI (what a caller loses without them); the retention job; and my own storage design, which uses the table's prompt rows to decide whether a kept view can be trusted (`../storage-the-tables.html#trust`): say what that check would need instead.
6. **Tests and incidents.** Tests whose name or comment describes a real duplicate or a real lost reply this table caught; any mention in `RELEASE_NOTES.md` or `docs/` of a user-visible fault it fixed.

## Then

One table, one row per job of the operations table: who needs it today; whether it is reachable for an agent that dies with its connection; who owns it after the change-over; and **keep, move, or drop** as the evidence reads, with the one fact that decides it. Then the smallest table that would remain if every "drop" and "move" were taken, or "none".

## Checks before you send

1. Three caller rows found again by a plain text search.
2. Every "nobody owns this afterwards" says where you looked.
3. A count at the top: jobs found; keep, move, drop.

One message to the Lead with the file's path and that count, and a line confirming it shows as delivered.
