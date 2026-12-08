# Harness piece 1 · independent delivery review (Checker duty: review)

Commissioned by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026.

- **Target:** pull request 443 of agentswitchboard/agent-collaboration, branch `feat/harness-work-calls`, head `c305448681d12867c88a20b4a6ac48c4553dbb40`, against main `ca31f9ca504cff6d0b4a223ff34f6481ae759f53`. Ten numbered commits and one merge of main; 79 files, +4,836/−1,428. Protected: the branch, the pull request, main. You change none of them.
- **Reviewer:** codex-local `01a20e65-83b7-7711-a1c6-587889edf97d`. You reviewed this piece's design four times and its plan four times, and wrote none of its code. Same model lineage (OpenAI Sol) as the Implementer and Verifier: no different-lineage reviewer is seated, and your report should say so.
- **Governing sources:** the plan `2026-11-25-piece-1-work-calls-cross-the-contract.md` beside this file, whole, including "R12 for the work calls", "Proof, sharpened by the Verifier's challenge", "R17, added 25 November" and "What changed, and why"; the design pages `../specification.html`, `../program-design.html`, `../verification.html`; the work-seam map and the type closure table in `../../../evidence/2026-11-25-reading-and-checks/`. The owner's ruling D33 (the trait and the types it names live in the small crate under the controller and every harness).
- **Evidence others produced (inherited claims, not proof until you open them):** the Implementer's entries and receipts under `/Users/shravansunder/code/projects/codex-router.feat-harness-work-calls/tmp/2026-11-25-harness-piece-1/`; the Verifier's entries under `/Users/shravansunder/code/projects/codex-router.verify-link-run-registration/tmp/2026-11-25-harness-piece-1/`; the pull request's description and hosted checks.
- **Access:** review-investigation. Read anything in the repository; fetch and check out the head detached in your own worktree (`/Users/shravansunder/code/projects/codex-router.feat-person-link-on-the-mac-door`); run the narrow tests and checks you judge decisive there, through the signing runner as `AGENTS.md` says (this Mac needs `CC=/usr/bin/clang CXX=/usr/bin/clang++`); scratch under that worktree's `tmp/`. No push, no edits to the branch, no staging or production, no Router process control, nothing under `$HOME/.codex*` or `$HOME/.codex-router*`, no provider or session transcripts.

## The question

Is this change correct, is it what the plan says, and does it change nothing a session, a caller or a harness can observe, apart from the one deliberate change the plan names? One full report, findings ranked most severe first, each with file and line, a concrete failing scenario, and whether it is new in this change or was there before.

Look hardest where a wrong build could still pass the tests:

1. **The moves.** Every moved type against its old definition: derives, Serde attributes, validators, constructors, names. Do the four byte-level tests really pin the schema export, the content's profile wire form and the input id's string form, and were they written before the move (commit order)? Anything moved that the plan does not list, or listed and not moved.
2. **The catalogue split.** The data record, the wrapper, the three work-boundary conversions and no fourth. Is a snapshot held from before a late readback really untouched afterwards, or do the wrapper and the record share state?
3. **The trait and R12.** Is it object-safe, free of provider and Tokio types, and does each refusal reason map to its valid moves through one exhaustive match? The three rejected-offer reasons: are they told apart by exactly the two conditions that were in the transport's if-statement, and does anything else change in `offer`?
4. **The one deliberate change.** For "this authorization is already on record" the Host takes the offer back and reports that result. Can that path be reached by the session machine today? If it can, what does a caller now see that it did not before?
5. **Order and lifetimes at the callers.** `authorize`, the notice hand-over, take back, begin cancel and send cancel in the Host: same order of reserving, installing the approval, giving its lease to the run, the "still wanted" checks, the claim guard around the whole hand-over, the time written only after "taken". The cancel wait: marks before it reserves; discards before it revokes; same task tracker; the stop signal looked up by the Host with its never-firing default; no second list of routes.
6. **Content.** Preparation's refusal at the same point with the same error and order; the frames ACP writes unchanged for the five shapes and for a compaction; no second validator.
7. **Test-only code.** The debug-only guard-lifetime witness in `switchboard-message-custody` and the counting witness at the binding: can either reach a release build; does the witness read the real borrow or a hand-set flag; did the custody policy change (it must not have).
8. **The merge of main** (`8accdbfd2`): its one conflict, in `session_owner/owner_ports.rs`.
9. Anything the plan does not name that the change adds, and any existing test whose assertion changed.

Also: is this change user-facing in the sense of `AGENTS.md`'s release rule; and the public-repository rule (no secret, account id, machine id, real hostname or home path) over the whole diff and the commit messages.

## Output

`tmp/2026-11-25-plan-recut/review-harness-piece-1-code.md` in your worktree. First line: `ACCEPT`, `ACCEPT WITH FIXES` (list them) or `DO NOT MERGE`. Then the findings, what you ran with commands and counts, and what you did not cover. One line back to the Lead with the path and the first line.
