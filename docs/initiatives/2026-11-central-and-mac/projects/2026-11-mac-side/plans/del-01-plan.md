# DEL-01 implementation plan: the session store and the session events become crates of their own

Written 21 November 2026 by the Mac Lead. It carries out the reviewed design
`../del-01-store-and-events.html` (rule R38, check V5). The design decides; this plan orders the work.
Where they disagree, stop and tell the Mac Lead.

## Base and inputs

- Start from `origin/main` **after DEL-08 (PR 337) has merged**. DEL-08 edits the event hub this
  deliverable moves. Do not start on an older base.
- The design was written against `c172f363b`. Its facts were re-checked against the DEL-08 branch
  (`3e9364008`, which contains main `19d097732`) in
  `/Users/shravansunder/code/projects/codex-router.feat-acp-cli-actions/tmp/2026-11-21-del-01-plan-input/input.md`.
  Read that file whole before the first edit: section 1 lists every fact that changed, section 2 has the
  109 consumer files by crate with the import paths that change, section 3 the five migrations with their
  byte digests and the 17 SQLx descriptions, section 5 the risks. Its section 4 is a helper's draft; the
  slices below are the plan.
- `AGENTS.md` at the repository root is binding: every cargo command through the signing runner, no
  Python, no git stash, commits `--no-gpg-sign` and never `--no-verify`, no amend, files under 1,000
  lines, no wall-clock waits, no source-scan tests, never touch the production Router, nothing read under
  home `.codex*` or `.codex-router*`. `CARGO_TARGET_DIR="$PWD/target"`.

## What must be true at the end (from R38)

- Two new crates, `switchboard-session-store` and `switchboard-session-events`, hold the six files that
  leave `collaboration-runtime`, with their tests, the five migrations and the rebuild trigger.
- Nothing a caller sees changes. No table, column, flag or setting is added. The five migration files
  are byte-identical to today's, so a database made by an earlier build opens with its history unchanged.
- Each new crate's outgoing dependencies are exactly the lists on the design page, and the build's
  closed comparison refuses anything else.
- No test is lost: the same cases run before and after, by name, with the same ignore status.

## Before the first move

Record, on the base commit and keep under `tmp/` in the worktree: the list of tests for every affected
package (`cargo nextest list --profile ci --message-format json`, without features and under each real
consumer's test features); the six source files, five sibling test files and the migration root as the
move manifest; the SHA-256 of each of the five migration files. These are compared again at the end by
name, not by count.

Produce the historic database for slice 7 now, from a build of `c172f363b`, before anything moves: a
real database file with all five migrations applied and typed records in it, plus the expected records
written down independently.

## Slices, in order. Each is one commit that builds and passes its own checks

1. **Clock into the hub, alone.** The hub takes the Router's injected clock at both constructors and
   stamps `publish` from it. Pass the clock the Host already has at both of its hub construction sites
   (startup composition and the supervisor's fallback). No default clock inside the hub.
   Check: a new test that sets a manual clock and reads the activity time back through `sessions`.
   Wrong build: a hub on real time, or on a different clock than the one advanced.
2. **The cross-session lock test without a timer.** Rewrite the existing test that used a 250 ms timeout:
   hold session A's history with the existing hook, await B's publication while A is held, release A.
   Show it red on a build where B waits on A's lock. Keep DEL-08's race and reset tests untouched.
3. **The store crate.** Create `switchboard-session-store`; move the operation store, the session
   record, the uncertain-operations child, their tests, `build.rs` and the five migrations. Retarget every
   store user in section 2 of the input and remove the old re-exports. The hub, still in
   `collaboration-runtime`, reads the store from its new crate until slice 4. The service's
   `include_str!` path changes in this slice, because it must compile here. This slice also binds the
   store's closed dependency list and relocates the recorded two-module cycle, so the graph and the
   ratchet pass at this commit.
4. **The events crate.** Create `switchboard-session-events`; move the hub, the owner inbox, the
   inventory metadata and their four tests, keeping module paths and case names. Retarget the Host and
   the fixtures. `collaboration-runtime` uses the events crate only in its tests, so that edge is a
   dev-dependency. Keep the issued frontier captured under the one history lock, as DEL-08 left it. Bind
   the events crate's closed dependency list here.
5. **Test features.** Finish the feature wiring so each new crate's own tests run without a feature and
   each consumer's tests enable what they declare. Compile the test-support features as real downstream
   consumers use them (Cargo's feature unification can hide a missing edge in a wide build).
   Check: the before and after test lists match by package, module, name and ignore status.
6. **SQLx preparation.** Rename the package and paths in the preparation tooling and its fixture
   goldens. Check the five migration digests against the ones recorded before the move, and the full
   committed query metadata. Run the preparation check where SQLx bootstrap is available.
7. **The historic database.** A permanent test in the store crate opens the database made before the
   move and requires: the existing file opened (not recreated), zero migrations applied on open, and
   every record equal to the independently written expectation. Show it red with one numbered migration
   changed, and with a reader that defaults a stored value.
8. **Closed comparison, negative cases.** Table-driven: the store reaching the runtime or the MCP
   crate, the events crate reaching the Host or the MCP crate, each refused with the exact source,
   destination and kind. Both new packages must be present in the real graph (the comparison skips a
   package it cannot find).
9. **Stored source paths.** Retarget only the rows of the schema audit and the node-tap catalogue that
   name the six moved files. Do not rewrite historical paths.
10. **The gate.** The Rust workspace, the architecture check, the module-cycle ratchet run normally
    (no bless), clippy with warnings denied, fmt, **both** TypeScript packages CI runs
    (`verification` and `scripts/verification/tui`, with the pinned Node), and every other step of the
    Static validation job in `.github/workflows/ci.yml`. Build with `--locked`.

The live journey of V5 (a saved Claude session on Haiku across a restart of the debug Host, Load, the
earlier marker on the kept side of DEL-08's `snapshotEnd` and a new one live; and a Codex create on Luna
read by its operation id) is the Verifier's, on the final head, not the Implementer's.

## Stop and message the Mac Lead if

- a migration file would have to change by even one byte, or a new table, column, flag or setting
  seems needed;
- anything a caller at the interface sees would change;
- a dependency outside the design's two lists is needed, or the events crate cannot be a
  dev-dependency of `collaboration-runtime`;
- a test cannot be carried over by name;
- a slice cannot build on its own.

## Handback

Kept current in `tmp/2026-11-22-del-01-build/handback.md` in the worktree: per slice, what moved or
changed, the commit, commands with pass and fail counts and exit codes, the wrong-build run for each new
or rewritten test, and what stays unverified. Commit locally; do not push.
