# Reading brief · who reads creator and approver on the Mac today, and what the register call must carry for the project

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 27 November 2026, 08:23 EST. Two readings the session design lists as owed before anything is built (`session-persistence-step-2.html#open`, design tree `6b2fd7944`). Nothing is built from this brief.

## Role

You read source and the owner's records and report with file and line. No product changes, no builds, no tests, no agents, no Python. One Markdown file under `tmp/2026-11-27-creator-readers-and-project/` in your worktree. Never read anything under a home `.codex*`, `.codex-router*`, `.claude*` or `.cursor*` folder.

## Part 1 · every reader of a session's creator and approver on the Mac

The owner decided this morning (sessions D76) that the Mac's session row keeps no copy of who created a session or who approves for it: Central has delegates and parents. Today's saved record has both (`crates/switchboard-session-store/src/provider_session_record.rs`, fields `created_by` and `approver`). Your review named settings, notices, cancel, restore and the session list as readers.

At `origin/main` `874324e015fe7d3de16a137baea6ecee1f1ab760`, for every product read of either field (follow the value from the stored record to its last use; tests are not readers):

1. file and line of the read, and the request or event that triggers it;
2. what the reader decides with it (who may change a setting, whom a permission request goes to, who is told, what a list shows);
3. where the same fact is, or will be, at Central: quote the record or rule (sessions D5, D19, D76; initiative D15; the approvals project's rules under `../2026-11-approvals/design.ts`) or the code (`crates/fleet-actor-identity/src/approval_chain_fact.rs` and its callers), or say "nowhere found" and where you looked;
4. one of: **gets it from Central** (name the call that exists or is designed), **goes away with an interface the owner has retired** (name the decision), **needs a decision** (say exactly what is undecided).

## Part 2 · the project and workspace on the register call

Pull request 404 (branch `origin/feat/central-session-project-and-workspace`, open since 24 November) adds a required project choice to starting a session, from the owner's Fleet rules. The session design replaces Central's create and bind with one register call sent after the agent has given its id, and it must not drop that rule silently.

1. **The owner's rule, in his words.** Find Fleet R7 and R8 and the decisions behind them (the initiative's records under `docs/initiatives/2026-11-central-and-mac/` and `docs/specs/` in the design tree; the pull request's description names them). Quote each rule and each owner source, with file and line, and say for each whether it is owner-decided or a Lead's wording.
2. **What 404 adds, exactly.** The request field and its variants (`StartProject`), each refusal reason, what the reservation reply carries, migration `0016`, and where the admission check runs relative to the session transaction. File and line on that branch.
3. **Carried onto a register that comes after the launch.** For each check 404 makes at create: can it be made at register with the same inputs; what does a refusal mean now that the agent has already been launched (the design throws the conversation away); and does anything in 404 depend on the reservation, the operation id, the attempt or the digest, which the new design removes.
4. **What the Mac must know to send it.** Which of the project, the workspace and "same as parent" the Mac has when the agent gives its id, and where each comes from in a start request today (CLI, MCP tool, picker). Name any that no start request carries today.

## Then

Two tables: Part 1, one row per reader with its disposition; Part 2, one row per check of 404 with "at register: same / changed / cannot". Under them, a short list of what the owner would have to decide, each as one sentence, and nothing else as a recommendation.

## Checks before you send

1. Three rows found again by a plain text search.
2. Every "nowhere found" says where you looked.
3. A count at the top: readers found and their dispositions; checks of 404 and how many carry over unchanged.

One message to the Lead with the file's path and the count, and a line confirming it shows as delivered. Your last five messages did not reach me although every file did.
