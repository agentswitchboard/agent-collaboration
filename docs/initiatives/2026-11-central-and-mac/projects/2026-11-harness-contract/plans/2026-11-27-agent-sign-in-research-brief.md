# Research brief · how a Router can own the sign-in of Antigravity and Cursor

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 27 November 2026, 05:37 EST. Research for a design conversation with the owner. Nothing is built from this brief.

## Why

The owner, this morning, with spelling fixed: "for agy I do want us to control login, it's like Codex, we use the Google OAuth, no? With Cursor it's also OAuth, so it's fine if we control it rather than depend on global. What do T3 and Orca do? What do you think?"

Today the Router owns the accounts of Codex and Claude: it runs their OAuth itself, keeps the credentials, and carries their model traffic through its proxy. Cursor is launched over ACP with no account handling at all and uses whatever login the Cursor CLI has on the Mac. Antigravity (`agy`) is not in the Router. He wants the Router to control both sign-ins and not depend on a global login. I need facts before I say how.

## Role

You read source and documentation and report with file and line or URL. No logins, no logouts, no model traffic, no account changed, nothing started that contacts a provider except a tool's own `--help` or `--version`. Do not read credential files or print anything from them; where a tool keeps its credentials, report the path pattern and the format's field names from source or documentation only. No Python. One Markdown file under `tmp/2026-11-27-agent-sign-in/` in your worktree.

## What to find

1. **T3 Code** (`~/code/opensource/agent-workspaces/t3code`, name the commit). For each agent it supports (Codex, Claude, Cursor, Antigravity, any other): who performs the sign-in (the app as OAuth client, or the agent program with the app driving it); the exact mechanism (I saw `apps/server/src/provider/AntigravityAuth.ts`, `antigravityAuthSupport.ts`, `antigravityCallback.ts` and a `ProviderAuthController`: read them whole and explain the flow step by step, including the ACP calls and the callback forwarding); where the credential ends up and who can read it; whether one install can hold several accounts of one agent and how a session picks one; whether sign-in is isolated from the user's global login for that tool (a separate home or config directory, an environment variable) or shares it; how it learns quota or usage (`antigravityUsageLimits.ts`).
2. **Orca** (`~/code/opensource/agent-workspaces/orca`, name the commit): the same questions.
3. **The agents themselves.** For `cursor-agent` and `agy` as installed on this Mac (versions from `--version`), from their help, their documentation and any open source: every way to authenticate (interactive login, API key, environment variable, ACP `authenticate` methods and their ids); where credentials are stored and which environment variable or option moves that location; whether the model endpoint can be changed (`cursor-agent` has `--endpoint` / `CURSOR_API_ENDPOINT`) and whether anything documents a compatible proxy; whether usage or quota can be read.
4. **What the Router already has.** At `origin/main` `874324e015fe7d3de16a137baea6ecee1f1ab760`: how `crates/acp-provider-adapters/src/cursor_behavior.rs` uses the ACP authentication method `cursor_login` today and what happens when Cursor is not signed in; how the Router's own Codex and Claude logins work in one paragraph each (`crates/codex-router-cli/src/account.rs`, `crates/codex-router-auth`), so the comparison is exact: who is the OAuth client, where the token lives, how it reaches the agent.

## Then, one table

For Cursor and for Antigravity, three ways the Router could own the sign-in, each marked **possible from what you read**, **not possible**, or **unknown, and what would settle it**:

- the Router drives the agent's own sign-in into a location the Router chooses, per account, and starts each session pointed at one of them;
- the Router is the OAuth client itself, keeps the token and hands it to the agent at launch;
- the Router also carries the agent's model traffic, as it does for Codex and Claude.

## Checks before you send

1. Three claims about T3 Code or Orca found again by a plain text search.
2. Every "unknown" says what you searched and where.
3. Nothing in the report is a credential, an account name or an address.

One message to the Lead with the file's path and the table in the message; a second line confirming it shows as delivered.
