# Inventory brief · what is where today, against the structure the owner designed

The Lead, 27 November 2026. For three helpers reading in parallel. **Read only: no builds, no edits to product code, no new worktree, no clone, no new cargo build folder.** Product: main `d17154cc7e21b7622f35175641907df774193787`, read with `git show` and `git grep` against `origin/main` from the worktree you are in.

## Why

The owner stopped a merge today. A file that is part of the session controller sits in ACP's crate, and ACP's crate also holds a test-only copy of the controller's executor (about 1,750 lines) that some 90 of ACP's tests run through. I was about to add a crate to keep that working. His words: "let's fully inventory and properly lay out what should go where", "we want proper structure or it's going to be badly engineered and shoot us in the foot", "think of our future selves".

You are gathering evidence. **You classify by the rubric below and flag what does not fit. You do not design, propose moves, or rank work.** The layout and every verdict are the Lead's, made from your tables.

## The structure the owner decided (the rubric)

From his recorded decisions (harness contract D26, D33, D54; initiative D9; his words of 21 and 25 November on the Host and on the harness):

```
Host                      starts things and wires them. No logic, no schema.
  │ builds and injects
  ├──────────────► session controller      decides and runs a session: the session task (the loop),
  │                  │                     the executor that carries out its effects, the registry,
  │                  │                     the door callers use. Names no harness.
  │                  ▼
  │                contract crate          the trait a harness implements, and its types. Nothing else.
  │                  ▲
  └──────────────► a harness               ACP today; Codex app-server and Claude's SDK to come.
                     │                     Implements the trait. Keeps its own mechanics behind it
                     ▼                     (wire, agent process, protocol). Names no controller.
                   shared harness code     written once for every harness. Uses the contract and the
                                           state machine library.
```

Also his: a state machine lives in the crate whose logic it is, not in a crate named for machines. The core and the traits must not assume ACP. Harness-specific behaviour is injected through traits.

Tests, by the same structure: a harness's own tests drive it through the trait with a scripted caller. The controller's own tests drive it with a scripted harness. Tests that need the real controller and a real harness together live above both.

## What to return, one row per Rust file

| Column | What goes in it |
| --- | --- |
| Path | from the repository root |
| Lines | |
| Kind | `product`, `test` (compiled only for tests), `test-support` (compiled under a feature for other tests to use), or `mixed` (say which parts) |
| What it does | One sentence, from reading the code, not from its name or its doc comment alone |
| Role | Exactly one of: `contract` · `shared harness code` · `session machine (pure)` · `controller` · `ACP harness` · `harness adapter (per provider)` · `Host composition` · `other service: <which>` · `test of <role>` · `test fixture for <role>` · `unclear` |
| Decides the role | The imports or items that decide it, with line numbers: does it name ACP's wire or protocol types, the session task or session machine types, Host types, the contract's trait |
| Crossings | Every place it reaches across a line of the picture above. For example: a file in ACP's crate that names session task or session machine types; a file in the Host that decides something rather than wiring; a controller file that names an ACP type; shared code that names a harness. Line numbers. `none` if none |
| Used by | The crates that use it (for product and test-support files) |
| For a test file: what it really exercises | One of: `the harness alone through the trait` · `the harness through its internals` · `the harness plus a stand-in controller` (name the stand-in) · `the controller with a scripted harness` · `the controller plus a real harness` · `pure logic` · other, said plainly. And which fixture it uses |

After the table, three short lists:

1. **Duplicates:** two pieces of code that do the same job in two places (for example two implementations of one trait where one is test-only and non-trivial). Name both, with sizes.
2. **Does not fit the rubric:** files whose role you marked `unclear`, with what you saw.
3. **What you did not read**, and anything you inferred rather than read.

Separate what you read from what you infer. No recommendations.

## Who reads what

| Helper | Scope | Start from |
| --- | --- | --- |
| A | `crates/acp-client-runtime/src` (172 files with tests beside them; include `src/test_support`) and `crates/acp-provider-adapters` | nothing earlier covers these file by file |
| B | `crates/codex-router-host` (376 files). Session, provider and harness files get full rows. Files of other services (messages, collaboration, startup, CLI and so on) get a short row: path, lines, kind, one sentence, `other service: <which>` or `Host composition`, and crossings only if they hold logic that is not wiring | `docs/initiatives/2026-11-central-and-mac/evidence/2026-11-26-controller-move/controller-move-inventory.md` and `evidence/2026-11-27-controller-move/what-still-holds-full-tables.md` in the design tree. Refresh them at this main; do not trust them unread |
| C | Every test outside those `src` trees: `crates/acp-client-runtime/tests`, the Host's test directories, `crates/codex-router-test-support`; and the three small crates whole: `provider-session-machines`, `switchboard-harness-contracts`, `switchboard-harness-shared-mechanics` | `evidence/2026-11-27-controller-move/tests-homes-full-table.md` in the design tree |

## Where to write

One file each, in the design tree, not committed:

`/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/evidence/2026-11-27-structure-inventory/` as `a-acp.md`, `b-host.md`, `c-tests-and-small-crates.md`.

Then a short message to the Lead: the path, the row count, the three or four things that stand out most, and what you did not read. If you cannot finish in one pass, send what you have with the rows still missing listed; do not go quiet.

## Added 27 November, after the owner's next instruction: Antigravity

The owner: "since we are doing this, make sure ACP is also working with AGY." Antigravity is the third agent on the ACP harness (after Claude today and Cursor). The installed `agy` 1.5.18 has `agy acp`, an ACP stdio server; it answered the ACP hello on this Mac with protocol version 1, session load, resume, close and list. Nothing in the Router knows it yet: the protocol's `ProviderKind` has `ClaudeCode` and `Cursor`, and `acp-provider-adapters` has Claude, Cursor and a standard behaviour.

One more thing to record, in every scope:

**Names a specific agent.** A further column: every place **outside `crates/acp-provider-adapters`** where the code names Claude or Cursor specifically: a match or `if` on the provider kind, a type, constant, string, file name or launch detail that belongs to one agent, a test that only makes sense for one agent. Line numbers. `none` if none. Inside `acp-provider-adapters` (helper A): for each file, which agent it is for, and what a third agent would have to supply (which trait, which methods).

And a fourth list after the table: **what a new ACP agent would have to touch today**, as a plain list of those places. No proposal for how it should be instead.
