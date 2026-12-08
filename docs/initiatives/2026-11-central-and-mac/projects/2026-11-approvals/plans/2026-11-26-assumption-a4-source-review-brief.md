# Source review brief · how long each agent really applies a choice, and where it is kept (approvals assumption A4)

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 22:19 EST.

**Why.** The approvals design rests on an assumption that was read once by a helper at an older commit and never re-checked (`../index.html#A4`): "a provider's label does not say how long a choice lasts. Codex's accept-for-session is translated as 'always' and is session-only; Codex's 'once' for a permissions request is a grant for the whole turn; Codex has a kept allow and a kept deny written to its own rules file, where the effect can succeed before the write fails; Claude's 'always' is session-only for file updates and really writes the agent's settings for some others; Cursor's 'always' is not established." Rule R20 (only a person can grant something that lasts) and the shared types' `OptionDuration` and `KeptWhere` depend on it. It is mine to confirm, and four built deliverables wait on it. Its record says how it is settled: "Repeat the source review for each provider choice to establish how long it applies and where it is kept, leaving the duration unverified wherever the adapter supplies no evidence."

**Role.** You read source and report what it shows, at `origin/main` (`30b864735`). You do not run any agent, any Router, or any model. No file changes; no Python; results under `tmp/2026-11-26-approvals-a4/` in your worktree. Where the Router's code does not settle a point and an agent's own source is open and checked out under `~/code/opensource/`, read it there and name the commit; where it is closed (Claude Code) or not checked out, say "not established" and what would establish it. Do not guess from a label.

## The table

One row for every choice an agent can be offered through the Router today, for each agent kind the Router manages (Claude through ACP, Cursor through ACP, Codex): 

- the request it belongs to (a tool permission, a file change, a command, a permissions request, a question, whatever kinds exist), and the option as the agent names it;
- what the Router's adapter turns it into: the exact mapping code, file and line, and the option's label, effect, `OptionDuration` and `KeptWhere` as the adapter states them today (or that the adapter states none);
- **how long the agent really applies it**, with the evidence: this request only, the rest of the turn, the rest of the session, kept until changed;
- **where it is kept**: nowhere, the agent's memory, a settings file, a rules file (name the file);
- whether the effect can take hold before the write that keeps it has succeeded, and what then;
- "established from the Router's code", "established from the agent's source at <commit>", or "not established", for each of the two facts.

## Each sentence of the assumption, checked

Then take the assumption's five claims one at a time (the Codex accept-for-session; the Codex "once" on a permissions request; the Codex kept allow and kept deny and the order of effect and write; Claude's "always" for file updates against others; Cursor's "always") and for each say: holds, does not hold, or cannot be established, with the lines.

## What the types say today

From `crates/approval-request-protocol`: the definitions of `OptionDuration`, `KeptWhere`, `OptionEffect` and `OfferedOption` as merged, and every place in the workspace that builds an `OfferedOption` today, with what duration and place it states.

## Checks before you send

1. For three rows of your choice, the mapping line you cite is found again by a plain text search.
2. Every "established from the agent's source" names the repository, the commit and the file.
3. Count the rows marked "not established" and list them together at the end.

## What you return

`tmp/2026-11-26-approvals-a4/a4-source-review.md` and one message to the Lead with the path, how many of the five claims hold, and the list of what is not established.
