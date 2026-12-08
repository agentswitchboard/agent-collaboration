# Reading brief · does an agent's session id stay the same, and what does a load restore?

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 27 November 2026, 06:36 EST. Reading for the design of the Mac's one session row. Nothing is built from this brief.

## Why

The owner's decisions (sessions D28, D21, D57): a session is its address, this Mac's id plus the agent's own session id; the Router launches the agent, learns the id (for some agents only after the first message), then registers that address with Central once. The row the Router keeps is being designed with one test: a column is stored only if something reads it after a restart. Two facts about each agent decide what the row needs, and I have not verified either.

## Role

You read source and documentation and report with file and line or URL. No agents started, no model traffic, no logins, no builds, no Python. One Markdown file under `tmp/2026-11-27-session-id-across-load/` in your worktree. Never read anything under a home `.codex*`, `.codex-router*`, `.claude*` or `.cursor*` folder.

## For each of: Codex (app-server), Claude Code (by its SDK, and as it is driven today over ACP), Cursor (`cursor-agent acp`), and ACP in general (the protocol's own text)

1. **When does the session id first exist, and who makes it?** Before the first message, or only after it? Quote the call and its reply (for Codex: thread start; for the Claude SDK: where the id appears in the stream; for ACP: `session/new`).
2. **Does the id stay the same for the session's whole life?** Specifically across: a load or resume in a new process; a fork; a compaction; a resume after the agent program was upgraded. Where an agent can hand back a different id than the one asked for (a fork on resume, a new id on continue), say exactly when, and how a caller can tell.
3. **What does a load restore without being told again, and what must the caller supply?** Working folder, model, effort, mode or permission mode, tool servers, system prompt additions. For each: restored by the agent, must be passed again, or cannot be changed on load.

Sources, in this order: the product's own code that drives each agent at `origin/main` `874324e015fe7d3de16a137baea6ecee1f1ab760` (`crates/acp-client-runtime`, `crates/acp-provider-adapters`, `crates/codex-acp-adapter`, the Codex app-server client crates); the upstream checkouts under `~/code/opensource/` (name each commit); official documentation. Label each claim observed in source, documented, or inferred.

## Then, one table

One row per agent: when the id exists; stable or not (with the exact exception); what the Router must keep to load the session again. Under it, anything that would break "the address never changes" and what the Router would see when it happens.

## Checks before you send

1. Three claims found again by a plain text search.
2. Every "unknown" says where you looked.
3. A count at the top: agents covered; ids stable; exceptions found.

One message to the Lead with the file's path and the table; a second line confirming it shows as delivered.
