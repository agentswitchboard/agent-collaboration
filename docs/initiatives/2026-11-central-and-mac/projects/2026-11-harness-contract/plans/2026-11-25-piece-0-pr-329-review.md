# Harness piece 0 · pull request 329 onto main · independent delivery review (Checker duty: review)

Commissioned by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026.

- **Target:** pull request 329 of agentswitchboard/agent-collaboration, branch `fix/sessions-admission-follow-up`, head `483df40f3c8d4164d87f232de2da55dc6285f07d`, a merge commit with parents `5dd0262df` (the pull request before) and `97b37e636` (main). Against main it is 33 files, +1,815/−257. Protected: the branch, the pull request, main. You change none of them.
- **Reviewer:** codex-local `01a20660-d5e1-7873-9595-4d1b28c4b59f`. You wrote none of this code and reviewed none of its design. Same model lineage (OpenAI Sol) as the Implementer and Verifier: no different-lineage reviewer is seated, and your report should say so.
- **Governing sources:** the owner's delivery table of 19 November (a running session takes a notice into its current turn; an idle one begins a turn; a message never opens a session; there is no "busy"): `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/specs/2026-11-19-central-and-mac/deliverables/05-06-messages-across-the-link/messages.html`. The plan, with the Verifier's sharpened proof at its end: `2026-11-25-piece-0-pr-329-onto-main.md` beside this file. The pull request's own description (four defects that pull request 291 merged with). `AGENTS.md` at the repository root.
- **The Lead's ruling during the merge (part of the plan now):** the two sides had tests asserting opposites. The pull request expected a second notice to be refused as `NoticeDeferred::Busy` while a turn runs; main expected the running session to take it by steering. Main wins: its `ready` path is taken whole, `Busy` and `UnsupportedProgram` do not return. What the pull request contributes and must survive: a notice holds no admission, and waits only during another send's hand-off.
- **Evidence others produced (inherited claims, not proof until you open them):** the Verifier's report at `/Users/shravansunder/code/projects/codex-router.verify-link-run-registration/tmp/2026-11-25-pr-329/entries-verifier.md:14` and the raw log beside it; the Implementer's receipts in its hand-back; the hosted checks on the head.
- **Access:** review-investigation. Read anything in the repository; fetch and check out the head detached in your own worktree (`/Users/shravansunder/code/projects/codex-router.feat-message-custody`); run the narrow tests and checks you judge decisive there, through the signing runner as `AGENTS.md` says; scratch under that worktree's `tmp/`. No push, no edits to the branch, no staging or production, no Router process control, nothing under `$HOME/.codex*` or `$HOME/.codex-router*`, no provider or session transcripts.

## The question

Is this change correct as it will land on main, and does it keep the owner's delivery table? One full report, findings ranked most severe first, each with file and line, a concrete failing scenario, and whether it comes from the merge resolution, from the pull request before the merge, or was on main already.

Look hardest where a wrong build could still pass the tests:

1. **The code written in the merge.** `AdmissionClass::Notice { foreground }` in `crates/codex-router-host/src/external_provider_supervisor/provider_admission_policy.rs` and its use in `provider_owner_delivery.rs:272-290`. A notice is not blocked by the foreground prompt whose turn it steers. Is that the only earlier operation it may pass? Can the `foreground` it carries be stale (the turn ended, a new prompt took the session) by the time `blocked_by` reads it, so that a notice passes an operation it should wait for, or waits for one it should pass?
2. **A notice against an earlier operation whose outcome is unknown.** It is blocked, as on main. Under the delivery table, what then happens to the notice: does it wait and retry, or is it lost or reported in a way the table does not allow? Say what main did and what the head does.
3. **"Waits only during another send's hand-off."** What exactly releases the wait, and what re-offers the notice? Is there a state in which nothing does (the hand-off ends with a refusal, a cancel, a close, a lost connection)? Is the durable Seen row reopened in each?
4. **The idle case.** A notice for an idle session used to hold admission on main (`Independent`); on the head it holds none. Two notices, or a notice and a human prompt, arriving together on an idle session: who starts the turn, and can both?
5. **Main's behaviour that must be unchanged:** the Cursor case that cannot steer; the exact-steer notice whose provider answers "a prompt is required" (nothing more is sent); the provider-started-turn case.
6. **The four defects the pull request set out to correct** (its description): is each still corrected on the head, with a test that fails without the fix?
7. **Tests that changed meaning.** The pull request's `a_reserved_human_prompt_refuses_notice_even_before_the_owner_command` became `a_reserved_human_prompt_defers_notice_until_handoff_releases`; `assert_waiting_then_eligible` became `assert_waiting_then_steered`. Is anything the old tests protected now unprotected? `a_taken_notice_turn_gets_the_ordinary_running_refusal_for_a_human_prompt` still expects `Busy` for a human prompt sent with the refuse-if-busy policy: is that the caller's own request and nothing else?
8. **Test-only code in shipping paths:** `pause_before_owner_prompt_for_test` and `DeliveryAdmission::Direct` under `#[cfg(test)]`. Can either reach a release build?
9. Anything the plan and the table do not name that the change adds.

Also: is this change user-facing in the sense of `AGENTS.md`'s release rule (a version bump before merge)? And the public-repository rule (no secret, account id, machine id, real hostname or home path) over the whole diff and the commit messages.

## Output

`tmp/2026-11-25-plan-recut/review-pr-329-code.md` in your worktree. First line: `ACCEPT`, `ACCEPT WITH FIXES` (list them) or `DO NOT MERGE`. Then the findings, what you ran with commands and counts, and what you did not cover. One line back to the Lead with the path and the first line.
