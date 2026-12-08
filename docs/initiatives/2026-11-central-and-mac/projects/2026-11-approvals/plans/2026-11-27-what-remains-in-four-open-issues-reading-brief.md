# Reading brief · what exactly remains in four open issues, so each can be planned

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 27 November 2026, 10:04 EST. Reading only; nothing is built from this brief. It is filed under approvals for convenience; the four issues are in four projects.

## Why

Four deliverables are one or two work items from done and none waits on an owner decision. I need to know, for each open item, what is already on main and what is missing, with file and line, to write its build plan.

## The items (typed plan, design tree `4b73e7898`, under `docs/initiatives/2026-11-central-and-mac/projects/`)

| Deliverable | Open work item | Where its design is |
| --- | --- | --- |
| messages DEL-02 · the Mac's half of the message contract | "Receipt frames with resend" | `2026-11-messages/index.html` (rules R1, R3, R4) and its deliverable file |
| session-stream DEL-11 · step A, the typed item | "Fallback by the version a client asked for" and "The item joins the read slice export at one revision" | `2026-11-session-stream/specification.html`, `plans/2026-11-26-step-a-piece-2-the-export.md` |
| mac-cutover DEL-01 · one machine identity and the session address | "Do not read the old identity" and "Resolve local and machine addresses consistently" | `2026-11-mac-cutover/index.html` and its deliverable file |
| people-without-relay DEL-16 · generated types cut to the internal calls | all three items (classify the generated types; remove the person operation types; the drift test covers only the internal calls) | `2026-11-people-without-relay/index.html` and its deliverable file |

## For each open item, at `origin/main` `874324e015fe7d3de16a137baea6ecee1f1ab760`

1. **What the item requires**, quoted from the typed deliverable and the rule it serves.
2. **What is already on main** toward it: files, types, tests, with line numbers. Say "nothing found" with what you searched.
3. **What is missing**, as a list of changes in existing files ("in X, change Y") or new files, with the crate each belongs to and whether the crate layer policy (`crate_layer_policy.rs`, read it in both directions) allows the dependency each needs.
4. **What it touches that an owner decision governs** (name the decision), and anything that needs a decision that does not exist.
5. **A size guess**: files and tests, and whether it is one pull request.

## Rules

Source and records only. No builds, tests, agents or Python. Never read anything under a home `.codex*`, `.codex-router*`, `.claude*` or `.cursor*` folder. One Markdown file under `tmp/2026-11-27-four-open-issues/` in your worktree, with a count at the top (items read; ready to plan; blocked and by what). Three claims found again by a plain text search.

One message to the Lead with the file's path and the count. Your messages have not been reaching me although every file did; I watch for the file.
