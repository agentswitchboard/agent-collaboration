# DEL-15 part A: the Mac's core database, ported from pull request 307

Written 22 November 2026 by the Mac Lead, on the owner's instruction that night to bring the Mac's half of
the message system onto main by PORTING what is built. This part is the storage: the core database with the
machine identity, the outbox and the inbox. It does not touch the link.

**The design is the owner's**, in the design worktree: `docs/specs/owner-designs-2026-11-17/2026-11-19-link-and-mac-core/`
(`requirements.html` K1, K2, K3, K5; `specification.html` E1, E3 to E5, E7 and rules R1, R2, R5, R8, R9,
R11, R12, R15 to R19, R24, R25). Where this plan and the specification disagree, stop and tell the Mac Lead.

**The code to port** is on `origin/feat/link-router-inbox` at `5ef053a50` (pull request 307). Read with
`git show origin/feat/link-router-inbox:<path>`; never check that branch out or merge it (its diff against
main is 1,420 files and contains central code main has since replaced).

| On 307 | Lines | What it is |
| --- | --- | --- |
| `crates/collaboration-runtime/machine_local_migrations/20261118000000_outbox_items.sql` | 14 | the outbox table |
| `.../20261118000001_inbox_messages.sql` | 8 | the inbox table |
| `.../20261118000002_machine_identity.sql` | 7 | the machine identity, one row |
| `crates/collaboration-runtime/src/machine_local_store.rs` (+ test) | 108 | opens and migrates the core database |
| `.../machine_identity_store.rs` (+ test) | 87 | creates the id once, reads it |
| `.../outbox_store.rs`, `outbox_storage.rs`, `outbox_storage_contract.rs` (+ tests) | 993, 284, 742 | the outbox store and its storage contract |
| `.../inbox_store.rs` (+ test) | 408 | the inbox store: keep durably, then acknowledge; hand over once |
| `crates/collaboration-contracts/src/machine_identity.rs` | 118 | the machine identity contract type |
| `crates/central-link-client/src/outbox_views.rs` (+ test) | 187 | what a session sees of its own unsent writes |

## What to build

One new crate, `switchboard-machine-core-store`: the Mac's core database (the file the specification's R24
calls "the core database"; on 307 it is `machine_local.sqlite`, keep that file name). It holds the three
migrations byte-identical to 307 unless a rule below forces a change, the store that opens and migrates the
file, and the three stores. The owner's rule is that `collaboration-runtime` is not a home for new things
("runtime cannot be a good crate") and that the Host holds no logic: nothing in this part goes into either.

Rules that override 307 where they differ:

1. **Against main, not against 307's copies.** Every type the stores use from central's side (message ids,
   request ids, the write and reply payloads, the session address, the machine id) comes from the crates on
   current main (`workspace-ids`, `workspace-model`, `central-link-protocol`, `collaboration-mail-protocol`,
   `fleet-mail`). Where 307 used a type main has since replaced or renamed, use main's and list it. The one
   session address is machine id plus session id (owner, 18 November); a store that keys by the old
   three-part address is a finding to report, not something to port silently.
2. **The machine id is `workspace_ids::MachineId`** on main, a UUIDv7. If 307's contract type in
   `collaboration-contracts` duplicates it, do not port the duplicate: use main's and say so.
3. **Created once (R1, R2).** The identity store creates the row if absent and reads no earlier identity file
   or old Router state. A damaged or second row is a typed fault, never a reason to make a new id.
4. **Table names begin with their concern (R25).** 307's names (`outbox_items`, `inbox_messages`,
   `machine_identity`) already do; keep them.
5. **SQLite and Rust validation as AGENTS.md says:** CHECK only for booleans; states validated in Rust on
   write and on read; invalid stored values refused explicitly; SQLx checked queries with their offline
   metadata regenerated the way the repository does it; UUIDv7 keys.
6. **Typed.** Closed tagged unions, errors as Rust enums, no panics outside tests, files under 1,000 lines
   (`outbox_store.rs` is 993 on 307: split it by responsibility as you port, do not carry a 993-line file).
7. **Tests come across with their code.** Each ported test is shown failing on a wrong build once (pick the
   mutation the test's name describes). No wall-clock waits, no source-scan tests, injected clock only.
8. **Port by rule.** For each specification rule in the list above, name the code and the test that carry it.
   A rule with no code on 307 is LISTED as missing; do not invent an implementation for it in this part.

Not in this part: the link driver, the minute flush, receipts on the wire, the hand-over to a session, the
Host wiring, the enrollment credential. No table for anything else.

## Dependency rule

The new crate may depend on: the identifier and model crates above, `router-clock`, the repository's SQLite
access the way `switchboard-session-store` does it (read that crate first and follow it), and external crates
the workspace already has. Not on the Host, `collaboration-runtime`, a harness, the link driver, or any of
central's server crates. Add its rule to the architecture check in its own file, declared and resolved, by
kind and feature, with a failing example per guard.

## Hand-back

`tmp/2026-11-22-del-15a-core-store/handback.md` in the build worktree, kept current: head; a table, one row
per specification rule above: 307's file and lines, the new file, the test, ported as is / changed (what and
why) / missing on 307; every type replaced by main's; anything keyed by the old address; the migrations'
SHA-256 beside 307's; gate commands, counts, exit codes (the crate's tests, the architecture check, the
unblessed module-cycle ratchet, strict clippy, fmt, a locked build); wrong-build outputs; what was not run.
