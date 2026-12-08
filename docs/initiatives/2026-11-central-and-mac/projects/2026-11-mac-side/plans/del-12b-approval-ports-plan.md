# DEL-12 step 2: the approval ports, as compiling types

Written 22 November 2026 by the Mac Lead. The owner, that day: "maybe you guys didn't define the contracts
first?" This step is the contract between the ACP harness and the approval custody service on the Mac,
written as compiling Rust types before either side is built. It carries out the seams of
`../del-12-approval-core-on-the-mac.html` (third revision): "The seams, named", "The write, exactly",
"Who carries out each step", "What can end a wait". The design decides; where this plan and the page
disagree, stop and tell the Mac Lead.

## What it is

One new crate, `switchboard-approval-ports`. Declarations only: types, traits, and their doc comments. No
logic beyond validated constructors. It is the single home for these declarations; the harness interfaces of
DEL-07 will use them and declare no second set.

Allowed dependencies: `approval-request-protocol`, `workspace-ids`, and external crates the workspace
already has that a pure types crate needs (`thiserror`; `serde` only if a type crosses a process boundary,
and none here does, so expect none). Not allowed: Tokio or any runtime, the Host, the link crates, the
holder machines, any harness crate, any store.

## The declarations

Names are proposals; choose names that say what the thing is, two words or more, and say what you chose.

| Declaration | What it is | Who makes its values |
| --- | --- | --- |
| The exact scope of an ask | The local session, the run of that session, and the turn the ask belongs to. For a form, the turn current when it was admitted, fixed then | The harness, from what it proved at admission |
| The name of one waiting request | An opaque value that is never reused within a Router run, distinct from the agent's own request number | The harness, when it admits the ask |
| The ask | The scope, the name, and what is asked already in the approval system's own offer types (an approval with its ordered options, or a question with its ordered fields), each option stated with what it does, how long it lasts and where it is kept, using NotVerified where the agent does not say | The harness, after it has checked the agent's request can be carried without loss |
| Why an ask was not admitted | A closed list: cannot be tied to a session, tool or turn; an offer or an answer that cannot be carried exactly (with which: a number field, a constrained field, a plan, a non-session form, an unsupported shape) | The harness |
| The reply to write | Central's ending as the approval types give it (decided with the chosen option or the answers, cancelled, timed out), or the Mac's own refusal with its reason (session not known to central; stopped, with the cause; raise refused; no room) | Custody |
| "Write" and "let go" | Two requests from custody to the harness for one named waiting request: write this reply; let it go without a reply | Custody |
| The write's outcome | Not handed over; handed to the agent's connection; cannot tell | The harness, at the hand-over point |
| What ended on the Mac | For one named waiting request: the turn was told to stop; the session closed; the agent's connection is gone; the agent took this request back | The part that owns the fact: the session's owner or the connection, through the harness |
| The harness side, as a trait | "Write" and "let go", each returning the outcome | Implemented by the ACP harness later |
| The custody side, as a trait | "Here is an ask" (returns at once: accepted, or refused with why) and "this ended" | Implemented by the custody service later |
| The read of a session's central id | "Which central session is this local session?": an id, or not known | Implemented by the session work later (DEL-14) |

Rules the types must make hard to break:

1. The harness cannot build a reply; custody cannot build an ask or an outcome. Constructors are private to
   the side that owns the value where Rust allows it without a second crate; where it does not, say so.
2. The name of a waiting request cannot be built from the agent's request number alone.
3. No type here contains the agent's reply handle, an ACP or SDK type, a connection, or a secret.
4. Every union is closed. No stringly state. Errors are enums. No panics.
5. A cause for "what ended" maps to exactly one of central's stop causes (turn stopped, session closed,
   provider connection lost, ask withdrawn), by a total function in this crate, tested.
6. An option's meaning is never derived from its label or id.

## Slices

1. The crate, the declarations, doc comments on every public type saying what it is and who makes its
   values. Compile-only reading tests: each closed union matched exhaustively; the stop-cause mapping total.
2. Compile-fail checks for rule 1 and rule 2, in the way the repository already does such checks (read how
   `harness-contracts` or the session read types did it on main; if the repository has no compile-fail
   harness, use visibility plus a test in a second test crate that can only use the public surface, and say
   so). No source-scan tests.
3. The dependency rule in the architecture check: declared and resolved, normal, build and dev, by feature,
   from Cargo metadata, with a failing example per guard. Keep it in its own file.

## Rules for the builder

Based on current origin/main (it has the approval types, the stop cause AskWithdrawn, and the approvals
machine). All Rust through the signing runner; narrowest scope; stop under 20 GB free. Files under 1,000
lines. No doc comment on a type with a published schema (none expected here). Commit `--no-gpg-sign`, never
`--no-verify`, no amend, no stash, no force. No push, no pull request. No version bump.

## Hand-back

`tmp/2026-11-22-del-12b-ports/handback.md` in the build worktree: head; the names chosen and why; each rule
with how the types enforce it and its test; anything in the design the types could not express, with the
exact sentence; the dependency lists by kind; commands, counts and exit codes; what was not run.
