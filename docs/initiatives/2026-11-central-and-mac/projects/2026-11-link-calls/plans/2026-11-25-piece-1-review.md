# Link piece 1 · independent delivery review (Checker duty: review)

Commissioned by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026.

- **Target:** pull request 442 of agentswitchboard/agent-collaboration, branch `feat/link-run-registration`, head `22bee197feccb5d025a4caa8b15c82dbe0cbc121`, against main `97b37e6365a9d6cbc50723ce8bdb74eb8ec29c84`. Three commits, 108 files, +4,900/−342. Protected: the branch, the pull request, main. You change none of them.
- **Reviewer:** codex-local `01a20660-d5e1-7873-9595-4d1b28c4b59f`. You reviewed this piece's design six times and wrote none of its code. Same model lineage (OpenAI Sol) as the Implementer and Verifier: no different-lineage reviewer is seated, and your report should say so.
- **Governing sources:** the design pages `../specification.html`, `../program-design.html`, `../verification.html`; the plan `2026-11-25-piece-1-run-registers.md` with its sharpened proof and Amendments 1 to 3; your own plan notes in `../../../evidence/2026-11-25-reading-and-checks/review-link-4.md`.
- **Evidence others produced (inherited claims, not proof until you open them):** the Verifier's final table at `/Users/shravansunder/code/projects/codex-router.verify-link-run-registration/tmp/2026-11-25-link-piece-1/entries-verifier.md:119` and its raw log beside it; the Implementer's entries at `/Users/shravansunder/code/projects/codex-router.feat-link-run-registration/tmp/2026-11-25-link-piece-1/entries-implementer.md`; the pull request's description and hosted checks.
- **Access:** review-investigation. Read anything in the repository; fetch and check out the head detached in your own worktree (`/Users/shravansunder/code/projects/codex-router.feat-message-custody`); run the narrow tests and checks you judge decisive there, through the signing runner as `AGENTS.md` says; scratch under that worktree's `tmp/`. No push, no edits to the branch, no staging or production, no Router process control, nothing under `$HOME/.codex*` or `$HOME/.codex-router*`.

## The question

Is this change correct, and is it what the design and the plan say? One full report, findings ranked most severe first, each with file and line, a concrete failing scenario, and whether it is new in this change or was there before.

Look hardest where a wrong build could still pass the tests:

1. The registration exchange and the run gate's events: is `ConnectionLost` fed on every retired attempt; can a stale `DialStarted` strand the gate; can evidence from one attempt or binding publish "registered" for another.
2. The writer outcomes: `Untouched` (which causes), `DiscardUntouched`, `PossiblyWritten`, and `Flushed` whose frame the matcher then rejects.
3. Parking: a retired run with a same-key address change, a settings change, and a new binding; that `lease_source.end` is never called for it.
4. The matcher: its order of checks (connection, limit, correlation, kind and target), and what a reply at or after the limit does to a pending registration.
5. Status: one publication per change; nothing overwrites a terminal status; the registered watch is cleared on every exit; the Host and CLI shape, including a Host from before this change.
6. The three policy files and the dev-only Host fixture: can test support reach the shipping graph.
7. Behaviour this piece must not change: custody still reads the admitted signal; an unsolicited call reply no longer closes the connection (it did on main): is that within the Specification's R9, and is anything relying on the old close.
8. Anything the design does not name that the change adds.

Also: the public-repository rule (no secret, account id, machine id, real hostname or home path) over the whole diff and the commit messages.

## Output

`tmp/2026-11-25-plan-recut/review-link-piece-1-code.md` in your worktree. First line: `ACCEPT`, `ACCEPT WITH FIXES` (list them) or `DO NOT MERGE`. Then the findings, what you ran with commands and counts, and what you did not cover. One line back to the Lead with the path and the first line.
