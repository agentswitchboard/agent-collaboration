# Review brief · the plan for harness part two

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026, 22:17 EST. Duty: independent review of a plan. Source reading only: no build, no test, no new build folder.

## What to review

`2026-11-25-part-two-the-rest-of-the-contract.md` beside this file, at design commit `615daaf62`, against:

- its governing sources (it lists them), above all `../program-design.html` and `../specification.html`;
- product main `6f6e1684da7a1bf5f15e1d8c4af34ee97abbfcab`;
- the trial `e48da7352` (`crates/switchboard-harness-contracts/src/harness_provider.rs`, `attachment_contract.rs`, `dispatch_contract.rs`);
- the inventory `/Users/shravansunder/code/projects/codex-router.feat-message-custody/tmp/2026-11-25-harness-part-2/harness-part-2-inventory.md`.

Two pairs have started its step 0 (types only, in the contracts crate). They stop there for the Lead. Your review decides what the Lead tells them before ACP or the Host is edited.

## Questions, most important first

1. **Decision 3** (payloads the contracts crate cannot name cross as type parameters): does it hold against the crate rules as they are checked (`crates/workspace-architecture-check/tests/integration/workspace_boundaries.rs:77`, `crate_layers.rs`, `crate_layer_policy.rs`) and against rule R1 and decision D50? Is there a simpler way that keeps one model of a session event? What does it cost the Codex and Claude implementations later?
2. **Decisions 1 and 2** (the harness holds what it opened; listening belongs to the harness): read the executor's `restore`, its activation, and the creation executor. What does the Host do there today that would be lost, reordered or raced if it moved behind the trait: the order of replay before the restore result, the pause token, the fixture hooks, folder grants, the skill view sent before the live drain?
3. **The two tracks.** Is the file ownership table free of overlap? Which files will both tracks need that the table does not name? Is the one shared edit in `session_owner_execution.rs` enough?
4. **Decision 4** (the facts are today's facts; the harness, not the Host, reports "gone"): list every place the Host derives a fact from an ACP object today, and say whether the plan covers it.
5. **Decision 5** (the request policy is the neutral form of `InteractionPort`): what does `InteractionPort` carry that is ACP-specific and must not cross as it is?
6. **Step 3** (a scripted second harness drives the same executor): is it a discriminating proof that the executor needs no ACP type? What wrong build would still pass it?
7. **The Proof section and the wrong builds**: what required observation is missing for rules R3, R9, R10, R11, R12, R14?
8. **Decision 7** (the Router's own book-keeping stays in ACP for this part; moving it to shared code is the next piece): does leaving it make any part-two signature wrong for Codex?

## Output

One full report, everything you find, in `tmp/2026-11-25-plan-recut/review-harness-part-two-plan.md` in your worktree. First line: `READY`, `READY WITH CHANGES` or `NOT READY`. Each finding: what is wrong, the file and line that shows it, and what the plan should say instead. Then one message to the Lead with the first line and the path.
