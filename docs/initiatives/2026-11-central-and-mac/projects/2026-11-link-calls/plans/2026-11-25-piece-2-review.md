# Link piece 2 · independent delivery review (Checker duty: review)

Commissioned by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026 19:44 EST.

- **Target:** pull request 444 of agentswitchboard/agent-collaboration, branch `feat/link-work-waits-for-registration`, head `7777d67afe6f9092815b9d4df51a3a905e895bcc`, against main `ca31f9ca504cff6d0b4a223ff34f6481ae759f53`. Three commits; 39 files, +1,795/−144. Protected: the branch, the pull request, main. You change none of them.
- **Reviewer:** codex-local `01a20e65-83b7-7711-a1c6-587889edf97d`. You wrote none of this code. Same model lineage (OpenAI Sol) as the Implementer and the Verifier: no different-lineage reviewer is seated, and your report should say so.
- **Governing sources:** the plan `2026-11-25-piece-2-work-waits-for-registration.md` beside this file, whole, including the reader table, "Proof, sharpened by the Verifier's challenge", "What changed after the plan review" and the Lead's acceptance at its end; the link project's design pages `../specification.html` (R1, R15), `../program-design.html` (`#gates`), `../verification.html`; the evidence `../../../evidence/2026-11-25-reading-and-checks/link-piece-2-writers.md` and `link-piece-2-plan-review.md`.
- **Evidence others produced (inherited claims, not proof until you open them):** the Implementer's entries and receipts under `/Users/shravansunder/code/projects/codex-router.feat-link-work-waits-for-registration/tmp/2026-11-25-link-piece-2/`; the Verifier's under `/Users/shravansunder/code/projects/codex-router.verify-link-work-waits-for-registration/tmp/2026-11-25-link-piece-2/`; the pull request's hosted checks.
- **Access:** review-investigation. Read anything in the repository; work from an export of the exact head in your own scratch under `/Users/shravansunder/code/projects/codex-router.feat-person-link-on-the-mac-door/tmp/`, as you did for pull request 443; run the narrow tests and checks you judge decisive there, through the signing runner as `AGENTS.md` says (this Mac needs `CC=/usr/bin/clang CXX=/usr/bin/clang++`). No push, no edits to the branch, no staging or production, no Router process control, nothing under `$HOME/.codex*` or `$HOME/.codex-router*`, no provider or session transcripts.

## The question

Is this change correct, is it what the plan says, and after it is anything but the four housekeeping frames written on a connection before its run is registered? One full report, findings ranked most severe first, each with file and line, a concrete failing scenario, and whether it is new in this change or was there before.

Look hardest where a wrong build could still pass the tests:

1. **Every reader.** Search the three crates at the head for every read of the admitted signal and of the registered signal (`watch_admitted`, `watch_registered`, `admitted_connection`, `registered_connection`, `is_admitted`, `is_registered`, `admitted_for`). Does each answer the question the plan's table gives it? Is there a reader the table does not list, or a path that hands a work frame to the socket without passing `LinkLaneHandle::handoff`?
2. **The exact connection.** Each "registered" read must be for the same attempt as the frame it permits. Can a registration of connection A let a frame prepared for A go out on B, or a frame for B go out while only A is registered?
3. **The split of `refresh_flush_wake`.** After a connection is admitted and never registers, is the clock anchor observed and the old drain fenced exactly as before this change? Does anything that used to run at admission now wait for registration and so not run at all for such a connection?
4. **The receipt mark.** Can a due mark still be consumed while the run is unregistered, on any path (the wake in `run_custody`, `next_receipt_minute`, a replaced mark)? After registration within the same mark, do the receipts go in that mark?
5. **The new wake.** With admission unchanged and the clock frozen, does registration alone wake the worker for every kind of held work (outbox flush, receipts, orphan probe, a status question asked again)? The Implementer proved the orphan probe; check the others by reading.
6. **A call from central before registered.** Both decode paths close the connection and write no reply. Is closing right for the unknown-call path when the frame is otherwise valid, and can central's own behaviour produce such a call in practice (the plan says it cannot, since no capability is advertised)?
7. **The fixtures.** The joined tests hold the acknowledgement above the byte stream and count frames at central's reassembled receive boundary. Could that observer miss a frame (a partial message, a frame on another socket, an interval between snapshots)? Do the three R15 cases each end with the receipt written once?
8. **Existing tests changed** to complete the acknowledgement before ordinary traffic: did any assertion change in meaning?
9. Anything the plan does not name that the change adds.

Also: the release rule (the Lead reads this piece as user-facing and will advance the version at merge; say if you disagree), and the public-repository rule (no secret, account id, machine id, real hostname or home path) over the whole diff and the commit messages.

## Output

`tmp/2026-11-25-plan-recut/review-link-piece-2-code.md` in your worktree. First line: `ACCEPT`, `ACCEPT WITH FIXES` (list them) or `DO NOT MERGE`. Then the findings, what you ran with commands and counts, and what you did not cover. One line back to the Lead with the path and the first line.
