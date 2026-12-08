# Review brief · the code for harness contract part two

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 26 November 2026. Duty: independent review of delivered code. You wrote none of it. Source reading only: no build, no test run, no new build folder; the builders' and the Verifiers' receipts are named below for you to open.

## What to review

The change `origin/main...0e2d09785421ba9b1d030d6423a455f87384312a` on branch `feat/harness-lifecycle-contract`, worktree `/Users/shravansunder/code/projects/codex-router.feat-person-approvals-cli` (read only for you; read with `git diff origin/main...0e2d09785421ba9b1d030d6423a455f87384312a` and `git show 0e2d09785421ba9b1d030d6423a455f87384312a:<path>`). 117 files, pull request 451 (draft). It is too large for one reader, so it is split between two reviewers by subject; each writes one full report on its half and notes anything it sees in the other half.

Against:
- the plan: `2026-11-25-part-two-the-rest-of-the-contract.md` beside this file: its decisions 1–8 and rulings 1–26, the review of the plan, and the Lead's reads of each step 0. The rulings win over the text above them;
- the Program Design for this project (`../program-design.html`, sections "payloads" and the table of pieces) and the owner's decisions D46, D56 and D59 in `../../../initiative-decisions.ts`;
- Track A's entries: `/Users/shravansunder/code/projects/codex-router.feat-person-approvals-cli/tmp/2026-11-25-harness-part-two/`;
- Track B's entries: `/Users/shravansunder/code/projects/codex-router.feat-central-signed-approvals-removed/tmp/2026-11-25-harness-part-two/`;
- the two Verifiers' entries: `/Users/shravansunder/code/projects/codex-router.verify-person-approvals-cli/tmp/2026-11-25-harness-part-two/` and `/Users/shravansunder/code/projects/codex-router.verify-central-signed-approvals-removed/tmp/2026-11-25-harness-part-two/`.

Known and not yours to re-find: inside the builders' sandbox the Cursor Node fixture cannot watch files, so those tests need host file-watch access; the capped ending suite ran with it. One debt is accepted and named: ACP's old `InteractionPort` and a `FixtureClient` adapter survive for tests only (`test_support/fixture_legacy_client.rs`), keeping about thirty integration tests on the old test doubles; the Verifier checked that the release binaries' feature graph excludes them. Piece 2C (the Router's own book-keeping into shared code) is not in this change.

## Reviewer one · the lifecycle half (Track A's rows)

1. **Is the contract neutral?** `switchboard-harness-contracts` depends on no crate of ours. No signature in it, or in the Host's session owner, names an ACP writer, an SDK route or a close marker (ruling 13). Follow every type that crosses: is any ACP type reachable from `SessionOwnerDoor`, `SessionOwnerExecution` or the composition in a non-test build, other than the ACP task loop and the place the Host builds the ACP provider?
2. **Payloads (D59).** The payloads cross as associated types chosen by the controller. Is there any place a payload is erased to a dynamic type, serialized to cross, or narrowed back by a downcast?
3. **The lifecycle calls.** `bind`, `open`, `configure_created`, `put_setting_back`, `close`, `opening_is_held`, `accept_settings`, `activate`, `use_settings`, `admit_again`, `retire`, `set_scope`: for each, is there a state in which the Host can call it and the binding does something other than refuse with a reason? Is any call made in a state the contract says is invalid?
4. **Restore and replay (R3).** A replay blocked after its first event, then a retire, then an older answer arriving; a complete multi-event restore in order against the restore answer, the skill view and the first live update; a harness that reports a short replay as complete. Do the tests hold each, through the production executor constructors?
5. **Two facts kept apart.** Owner-wide "harness gone" and run-scoped "run lost" (ruling 1, D56 as corrected). Is there any place one is produced from, or treated as, the other?
6. **The scripted second harness.** Does it drive the production `SessionOwnerExecution` and `SessionOwnerTask` and the real constructor, or a constructor only tests can reach? The writer-capacity hold and the work-observation sink are injected neutrally: can either reach a release build?
7. **The witness.** The work-observation rows must be byte for byte what part one wrote (the Verifier's pairing depends on it). The shared mechanics crate's dependency table must not have grown.

## Reviewer two · the requests half (Track B's rows)

1. **The request policy.** `RequestPolicy` is object-safe and is the only thing the Host implements (`HostRequestPolicy`). Is there any path from the wire to a decision that does not pass through it? Exactly one policy call per request under duplicates, a racing cancel, a scope replaced, and no scope.
2. **Managed refusal and cancel order.** The managed refusal's reply is queued before the cancel is requested. Is the order held by a witness of the wire, and can a wrong build pass by timing out?
3. **The approval lease.** Two install calls with one valid move each; installed and released before the offer; the provider-started turn's lease; exact retirement; the cancel path. Is there a path on which a lease outlives its turn, or a turn runs without one where the plan requires one? The observed-turn refusal: is nothing offered or resent?
4. **Owner recovery.** `give_up_owner(owner, inputs)` answers each input as withdrawn, taken, never offered or no evidence. "No evidence" must never be treated as not sent. An old owner that writes after its replacement is refused at the store and at the writer. Read the saved marks and the replay, not only the caller's reply.
5. **Harness gone.** Competing signals (the watcher, the prompt's lost path, the reader) produce one scoped loss; a loss while an opening is held; a loss while a close is pending; a stale loss after replacement leaves the replacement and its callers alone. For each: the pending request stopped and drained, queued inputs not sent, taken work reported truthfully, the session still there and unloaded.
6. **The tests that count.** Three of the Verifier's challenges were about tests that could pass before the event they claim to observe had been reduced (the late opening, the competing-loss count). Are there others of that kind in the new tests?
7. **What a caller sees.** Is any public answer, stored value, serialized name, log or probe string changed by this diff? The rename to `HostRequestPolicy` is of Rust identifiers and module paths only.

## Both

- Repository rules: no file over 1,000 lines; no source-scan test; no wall-clock wait; no new table or stored-data change; no new dependency edge outside the pinned tables; the module-cycle check green.
- A wrong build that would pass the whole suite is a finding. Name it.
- Not user-facing by design: say if you disagree (then a version step is owed).

## Output

One full report, everything you find, as `review-harness-part-two-code-lifecycle.md` (reviewer one) or `review-harness-part-two-code-requests.md` (reviewer two) beside your other reports. First line: `READY`, `READY WITH CHANGES` or `NOT READY`. Each finding: what is wrong, file and line, the failing scenario, and its weight (must fix before merge; should fix; note). Then one message to the Lead with the first line and the path.
