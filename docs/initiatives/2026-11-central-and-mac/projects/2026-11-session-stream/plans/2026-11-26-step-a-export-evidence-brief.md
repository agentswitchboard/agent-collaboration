# Evidence brief · how this repository publishes wire types today, and what the TUI's generator takes in

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 22:18 EST.

**Why.** The typed session item is on main (pull request 458). Its next piece is the export: the schema and written examples a client builds against, from one named revision. The consumer has asked that the export carry the validation rules themselves (the decimal grammar, identifier limits, the money grammar), not only "string". Before I design that piece I need facts about two things I have not read: how this repository already exports wire types for another consumer, and what the TUI's generator actually reads.

**Role.** You read and report. No file changes anywhere; no build needed unless a question below cannot be answered from source, and then only in your worktree's own `target`. No Python. Results under `tmp/2026-11-26-export-evidence/` in your worktree.

## Part 1 · this repository, at `origin/main` (`30b864735`)

1. **The approval request types' export.** In `crates/approval-request-protocol` (and wherever its export lives): how its types become something another language can use. Name the mechanism (which crate or derive), the feature that turns it on (I have seen `wire-export` in the architecture checks), where "the wire roots" are listed, the command that produces the output, where the output is written, whether the output is checked in, and what test fails when a type changes without the export being made again. Quote the lines.
2. **Any other export in the workspace:** every place a JSON schema or TypeScript type file is generated from Rust types (search for `schemars` schema generation, `specta`, `schema_for`, a `schema` folder, snapshot tests of schemas). For each: what, for which consumer, the command, the output's place.
3. **The read slice crates** (`switchboard-session-payloads`, `switchboard-session-calls`, `workspace-ids`): which of them already derive what an export needs; what the architecture checks say about their features and dependencies for "native, wasm and schema-generating builds" (the read slice's design names those three); whether any export of them exists today.
4. **What a derived schema says about a checked type.** For `ItemOrder`, `DecimalCount`, `ItemId`, `MoneyAmount`, `LineRange` and `IssuedPosition`: print the JSON schema each derive produces today (a small test or example run is allowed for this; remove it afterwards). I expect "string" with no pattern or length. Then say what this repository's version of `schemars` offers to put a pattern, a maximum length or a minimum on such a type: attribute or hand-written implementation, with one working line for each, checked by running it.

## Part 2 · the consumer, read only: `/Users/shravansunder/code/projects/agentswitchboard-tui`

That repository is not ours to change. Read it; write nothing there.

1. What its generator takes as input for the Router's types: a JSON schema, TypeScript types, something else. The file or folder it reads, the pinned Router revision it names, and the command that regenerates its client.
2. Which schema features its generator honours: `pattern`, `maxLength`, `minimum`, `format`, `const`, tagged unions by a `kind` field, `oneOf` against `anyOf`. For each, the line in its generator or its generated output that shows it, or "not found".
3. How it treats a decimal-text number today (it had a reviver that converted numeric fields by key name): where that code is.
4. The shape and location of the example files it expects for its fixture, if it reads examples at all.

## What you return

`tmp/2026-11-26-export-evidence/export-evidence.md` with both parts, every claim with its file and line, and one message to the Lead with the path and a five-line summary. Where something could not be found, say where you looked.
