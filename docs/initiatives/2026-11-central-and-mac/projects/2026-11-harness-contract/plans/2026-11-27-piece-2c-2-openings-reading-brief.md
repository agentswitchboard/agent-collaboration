# Reading brief · piece 2C-2: the opening of a session, and what in it is the Router's own

Written 10:43 EST, 27 November 2026, by the Mac Lead. A reading, source only, at `origin/main` `874324e015fe7d3de16a137baea6ecee1f1ab760`. You change no file in the repository and run no build.

## Why

Piece 2C moves the Router's own book-keeping out of ACP's code so that Codex and Claude's SDK write only their wire calls. Part 2C-1 (work offers, the close mark, turn membership) is planned: `2026-11-27-piece-2c-1-the-run-ledger.md`, beside this file. It leaves three things in ACP's crate that I have not read in full and must before I plan part 2C-2:

- the **route instance** (`LifecycleRoute`, `acp_transport.rs:98-142`), whose "removed" flag is set outside the transport's lock by the opening rows;
- the **lifecycle offer** (`OpeningOffer`, `owner_opening_instance.rs`), a lock-free claim the writer and a local retirement race for;
- the **held attempts**: the declared `OpeningPolicy` (`owner_acp_opening_policy.rs`) and the rows that own what was opened (`owner_acp_opening_row.rs`, `_step.rs`, `_edge.rs`, `_effect.rs`, `_receipt.rs`, `_restore.rs`, `_create.rs`, `_setter.rs`, `_observations.rs`, `owner_acp_lifecycle*.rs`, `owner_opening_disposal.rs`, `owner_wire/owner_opening_offers.rs`, `owner_wire/owner_session_open.rs`).

An earlier reading of the declared policy alone is in `../../../evidence/2026-11-26-piece-2c/book-keeping.md`, section 2. Use it; do not repeat it.

## What I need to know

1. **The life of one opening, as one table.** From "the controller asks to open" to "the run is live" and to each way it ends (created, loaded, resumed, refused, the route lost, closed, retired, the connection gone). For each step: the file and function, which lock it holds, what it writes (row phase, instance flag, lifecycle offer, the transport's route), and what it sends.
2. **Every place the route instance's "removed" flag is written or read**, with the lock held at that moment (or none), and what would observe a different order if the write happened under the transport's lock instead.
3. **Every place a lifecycle offer is created, taken, withdrawn or compared**, the same way.
4. **What in the rows is ACP's.** For each field of the row types and each variant of their states, commands and effects: is it the Router's own (an attempt's identity, a phase, a deadline, a held reply) or ACP's (a session payload, an ACP request or response type, a setter)? Give the type and where it is declared. Which of ACP's could become a type parameter without changing a function body, and which are matched on?
5. **What the contract already carries for this.** The lifecycle half of the harness contract (`switchboard-harness-contracts/src/harness_lifecycle.rs`, `lifecycle_opening.rs`, `lifecycle_facts.rs`, `lifecycle_settings.rs`) and which of the rows' types are already those.
6. **What a second harness would have to write today** to open, load, resume and close through the contract if nothing moved: list the functions it would have to re-implement that contain no ACP wire call.
7. **The tests** that pin this behaviour (the matrix and its expectations, the policy test, the refusal, late-receipt, payload and reply tests): for each file, what it drives (the policy alone, the rows, the real wire) and through which entry.

## What to send back

One file, `evidence/2026-11-27-piece-2c-2/openings.md` in the design tree (write it there, commit nothing), its path sent to me. **A summary of at most 250 lines first** that answers the seven questions in tables, every row with file and line; then appendices as long as they need to be. Say what you did not read. Where the code surprised you against this brief's wording, say so plainly: the brief is my picture, the code is the fact.
