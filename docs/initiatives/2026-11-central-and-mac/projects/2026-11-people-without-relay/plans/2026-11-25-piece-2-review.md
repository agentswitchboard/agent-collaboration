# People piece 2 · independent delivery review (Checker duty: review)

Commissioned by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026 20:52 EST.

- **Target:** pull request 445 of agentswitchboard/agent-collaboration, branch `feat/central-signed-approvals-removed`, head `3d3f1c62fceaaff2993891775f59d586185ab369`, against main `c253c97b4b9d41c26feb6b320eb474e940bddb1b`. Two commits (the base writer's captured rows; the cut); 54 files, +1,068/−2,442. Protected: the branch, the pull request, main. You change none of them.
- **Reviewer:** codex-local `01a20e65-83b7-7711-a1c6-587889edf97d`. You reviewed this piece's plan and wrote none of its code. Same model lineage (OpenAI Sol) as the Implementer and the Verifier; say so.
- **Governing sources:** the plan `2026-11-25-piece-2-signed-approval-routes-deleted.md` beside this file, whole, including your own plan review's six changes, the Verifier's sharpened proof and the Lead's acceptance at its end; the closure inventory and your plan review under `../../../evidence/2026-11-25-reading-and-checks/`.
- **Evidence others produced (inherited claims, not proof until you open them):** the Implementer's entries and receipts under `/Users/shravansunder/code/projects/codex-router.feat-central-signed-approvals-removed/tmp/2026-11-25-people-piece-2/`; the Verifier's under `/Users/shravansunder/code/projects/codex-router.verify-central-signed-approvals-removed/tmp/2026-11-25-people-piece-2/`; the pull request's hosted checks.
- **Access:** review-investigation, as for pull requests 443 and 444: an export of the exact head in your own scratch under `/Users/shravansunder/code/projects/codex-router.feat-person-link-on-the-mac-door/tmp/`; narrow tests you judge decisive, through the signing runner (`CC=/usr/bin/clang CXX=/usr/bin/clang++`). No push, no edits to the branch, no staging or production, no Router process control, nothing under `$HOME/.codex*` or `$HOME/.codex-router*`.

## The question

Is this cut correct and complete, and did anything a person's websocket, a Mac or the remaining signed routes depend on change? One full report, findings ranked most severe first, each with file and line, a concrete failing scenario, and whether it is new in this change.

Look hardest where a wrong build could still pass:

1. **The stored decision.** The decide digest's canonical bytes before and after (the old tagged enum arm against the new struct in `approval_person_commands.rs`): same keys, same values, same canonical form for every answer kind (an option, a question answer with each value kind, an unproven call). Is one vector enough, or does a kind exist that the vector does not exercise and whose serialization could differ? The captured base rows: do they really come from the base writer, and does the replay read them without rewriting?
2. **The shared proof code.** `person_proof/admission.rs` and `person_proof_store.rs`: the plan said leave them, your plan review said trim the approval-only parts. Is `decide_admission` for the remaining signed routes behaviourally identical (the permission is now always required: was it ever optional for them)? Is anything else in the used-proof path changed?
3. **Deleted, or only unreachable?** Search the head for every item on the delete list and for the three paths. Anything left that only the HTTP routes used; anything deleted that the websocket path, a Mac, or another route still needed (the build passing does not answer the second for test-support and wasm-only code).
4. **The private entries.** After the allowlist change, what does each host answer for the three paths, an unknown path and a malformed body, and do the tests assert the entry's own answer?
5. **The tests.** The disposition of each signed case: is any central behaviour now proven by nothing? Do the moved cases assert as much as their HTTP forms did (fractional times, the retention cutoff, the applying deadline, the publication failure)?
6. **The generated contract.** Exactly seven roots gone; what stays is byte-identical; no consumer in this repository or CI reads a removed declaration; the sign-in repository needs no change.
7. **Names.** Does anything still call itself a sign-in wire, a signed request or an HTTP route that no longer is one?
8. Anything the plan does not name that the change adds.

Also: the release rule (the Lead reads this as a change to what the shipped `central serve` does and will advance the version at merge; say if you disagree), and the public-repository rule over the whole diff, the fixture file and the commit messages.

## Output

`tmp/2026-11-25-plan-recut/review-people-piece-2-code.md` in your worktree. First line: `ACCEPT`, `ACCEPT WITH FIXES` (list them) or `DO NOT MERGE`. Then the findings, what you ran with commands and counts, and what you did not cover. One line back to the Lead with the path and the first line.
