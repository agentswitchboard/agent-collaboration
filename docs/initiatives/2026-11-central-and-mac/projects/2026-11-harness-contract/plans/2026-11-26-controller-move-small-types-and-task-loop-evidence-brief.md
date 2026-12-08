# Evidence brief · the small ACP-declared types the controller still names, and the task loop's surface

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 22:18 EST.

**Why.** Pull request 459 took ACP's error out of the controller's product code. What the controller's and mixed files still name of `acp-client-runtime` is two things: a handful of small types (about 58 uses) and the task loop (183 uses). Each small type needs a home the controller's crate may depend on, and I will not choose homes from names. One of them already surprised me: `ExternalProviderApprovalRefusalReason` holds a type of the session event model, which the contracts crate may not depend on.

**Role.** You read and tabulate at `origin/main` (`30b864735`). The index you hold was made before pull requests 458 and 459; make it again at this commit, or say exactly which tables you took from the old index and why they still hold. No tracked file changes, no Python, your worktree's own `target`, results under `tmp/2026-11-26-controller-move/small-types/`. Do not propose homes.

## Table 1 · each small type

For every item declared in `acp-client-runtime` that a Controller or Mixed product file still names, other than the task loop's (`session_owner_task.rs`): its full definition as written; every type its fields and variants name, each with its declaring crate; its derives and trait implementations, and any method whose body names something of ACP's crates or the ACP library; whether it is re-exported and from where; every product use from Controller and Mixed files (file, line, what the use is: built, matched, passed, stored in a field); every product use inside `acp-client-runtime` and `acp-provider-adapters` (count per file is enough); and every test that names it (count per file).

## Table 2 · what each candidate home allows

For `switchboard-harness-contracts`, `provider-session-machines`, `switchboard-harness-shared-mechanics` and `session-event-model`: the workspace crates each depends on today, and the exact rule the architecture check enforces for it (file and line of the rule, and its text). Then, for each small type of table 1, which of those four crates could declare it without adding a dependency the rule forbids. State it as a fact per pair (can / cannot, and the dependency that decides it). Do not recommend.

## Table 3 · the task loop's surface

For `acp-client-runtime/src/session_owner_task.rs`: every public item with its full signature; every type those signatures name, with declaring crate; everything the file imports; its tests and what they import. Then every product use of each public item from Controller and Mixed files, as a count per file with the first line. Then every use from `acp-client-runtime` itself, product and test kept apart, with file and line: I need to see exactly what in ACP still reaches the loop.

## Checks before you send

1. The uses in table 1 add up to the count your earlier table gave for the same items (about 58), or you say what changed since `f12b3f853` and why.
2. For two types of your choice, the definition you quote is found again by a plain text search.
3. For one "cannot" in table 2, show the rule's line.

## What you return

`tmp/2026-11-26-controller-move/small-types/small-types-and-task-loop.md` with the three tables and the checks, and one message to the Lead with the path and the counts.
