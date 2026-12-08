# Review brief · the plan for piece 2C-1, the run ledger

Written 10:26 EST, 27 November 2026, by the Mac Lead. For a Checker on Sol. Read-only: you change no file and push nothing. One report, everything at once.

## What you are judging

`2026-11-27-piece-2c-1-the-run-ledger.md`, beside this file: a plan, with its types, to lift three pieces of book-keeping out of ACP's transport into a plain record in `switchboard-harness-shared-mechanics`, as three declared state machines. Its claim is that **no call changes its answer**. My readings behind it: `2026-11-26-piece-2c-first-reading.md` (the third and fourth readings).

Read the code at `origin/main` `874324e015fe7d3de16a137baea6ecee1f1ab760`, not my account of it: `crates/acp-client-runtime/src/acp_transport.rs`, `acp_transport/lifecycle_routes.rs`, `acp_transport/restore_registration.rs`, `callback_router.rs`, `acp_transport_test.rs`, and every caller of the transport's calls in that crate.

## Questions, in the order that matters

1. **Is any answer different?** For each row of the plan's table of calls: does the ledger call plus what the wrapper keeps give the same result and the same state as today's code, for every state today's code can be in? Name each case where it does not. Look hardest at: `install_lifecycle_route` replacing an entry whose instance was removed; a run present in the map with a removed instance during hand-over, offer, close and "which run has this session"; `take_new_turn`, which sets eligible without checking today; `activate` on a closing run; `revoke` and give-up on slots of a retired run.
2. **The three tables.** Is any transition today's code can make missing from a table, or any refusal today's code treats differently from "do nothing"? Is membership really five states, or can `live` be false while a turn is set?
3. **The two-call hand-over.** Does a borrow-holding `ReadyHandOver` compile in the wrapper as sketched (the guard, the ledger field, the writer's `try_reserve`, the test pause points between the calls)? Does anything today run between the checks and the commit that needs the ledger?
4. **The invariant** that the wrapper's routes and the ledger's runs have the same keys: is there a call where today's code changes one without the other?
5. **What is left out.** Does anything else in that crate, or in the Host, read or write the three maps other than through the transport's calls?
6. **The generated tests.** Is any property implied by today's code and tests missing? Would each "wrong ledger" really be caught by its property and not by a table test?
7. **The split.** The plan leaves the route instance, the lifecycle offer and the cancel wait where they are. Is there a reason part 2C-1 cannot be built and merged before those are touched?

## What to send back

`tmp/2026-11-27-piece-2c-1-plan-review/report.md` in your worktree, its path sent to me. READY TO BUILD or NOT READY. Every finding with file and line in the code, what the plan says, what the code does, and what the plan would have to say instead. Say plainly what you did not read.
