# Harness project · piece 0, first half · bring pull request 329 up to main

Plan by the Lead, 25 November 2026. Product main `97b37e636`. Pull request 329 of agentswitchboard/agent-collaboration, branch `fix/sessions-admission-follow-up`, head `5dd0262df` (checks green on its own base, an older main).

## Why

The harness project's first piece changes the session machine, the task loop and the Host's executor. Pull request 329 changes the session machine and how deliveries are admitted. It must be on main, or closed, before that piece starts. It corrects four defects that pull request 291 merged with; that is worth landing.

## Governing sources

- **The owner's delivery table, 19 November** (it wins): `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/specs/2026-11-19-central-and-mac/deliverables/05-06-messages-across-the-link/messages.html`, section "An idle session, and a message that cannot be shown" and the table "What the sender is told". In short: a running session gets the notice **in its current turn**; an idle one **begins a turn**; a session stopped on an approval, a question or a sign-in: waiting, and which; not open: waiting; closed: refused; never queued; a message never opens a session. There is no "busy" for a notice.
- Pull request 329's own description, and pull request 291's four defects it corrects.
- The work-seam map, table 1 and its paragraph "What #329 changes in this table": `…/evidence/2026-11-25-reading-and-checks/harness-work-seam.md`.
- `AGENTS.md` at the worktree root.

## The conflict, as I read it (check it; do not take my reading as fact)

`git merge-tree origin/main origin/fix/sessions-admission-follow-up` reports two files.

1. `crates/codex-router-host/src/external_provider_supervisor/provider_owner_delivery.rs`, the admission class of a delivery. **Main** (after pull requests 418 and 441) classes a notice whose placement is "steer" as line placement, with an exact steer into the running turn. **329** adds admission classes `OwnerPlaced` and `Notice`; its last commit `5dd0262df` makes a notice hold no admission and wait while another operation is in the Host's hand-off custody, then be offered again (its tests: "pre_owner_notice_custody_yields_to_the_human_prompt", "a_reserved_human_prompt_refuses_notice_even_before_the_owner_command").
2. `crates/codex-router-host/src/external_provider_supervisor/tests/managed_notice_test.rs`: six hunks, about 500 lines.

The map notes that 329's branch, compared with main, lacks main's later exact-steer wiring for a notice.

## What the result must do

- Keep **both** facts for a notice: main's placement and exact-steer path (a running session gets it in its current turn; an idle one begins a turn), **and** 329's rule that a notice holds no admission and waits only while another send is in the middle of its hand-off, then is offered again. Waiting here is brief ordering, not a refusal: a notice must never be refused or left waiting because a turn is simply running.
- Keep 329's corrections for requested deliveries (two "start now or refuse" prompts cannot both be admitted; the owner places automatic sends, steers and queue requests).
- Keep every test case from both sides of the test file. Where two cases assert opposite things, stop and return it to the Lead with both cases quoted; do not pick one.

## Assignment

- **Task guidance:** Designed Outcome. **Span:** Cross-domain.
- **Worktree and branch:** `/Users/shravansunder/code/projects/codex-router.feat-sessions`, branch `fix/sessions-admission-follow-up`. The local branch is clean and 88 commits behind its origin: fast-forward it to `origin/fix/sessions-admission-follow-up` first.
- **How:** merge `origin/main` into the branch (a merge commit; no rebase, no force push). Read both sides of each conflict before resolving. Then the gates.
- **Allowed:** edits in that worktree; `cargo check/test/nextest/clippy/fmt` scoped to touched crates; the architecture check and module-cycle ratchet as `AGENTS.md` says; `pnpm --dir verification install --frozen-lockfile` if fixture tooling is needed; commit with `--no-gpg-sign` (never `--no-verify`, never `--amend`); push the branch.
- **Not allowed:** merging the pull request; touching pull request 424 or its branch; force flags; `reset --hard`; branch deletion; any Router process control; `$HOME/.codex*` or `$HOME/.codex-router*`; sign-in as a person; staging or production. The repository is public: no secret, account id, machine id, real hostname or home path anywhere.
- **Pair:** Implementer: see the address the Lead sends with this file. Verifier: codex-local `01a21354-f3b3-7b62-b539-88d589422092` (worktree `codex-router.verify-link-run-registration`). Lead: claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`. Trace: an entries file under your own worktree's `tmp/2026-11-25-pr-329/`, only you write it.

## Proof

- Every test of both sides passes on the merged head: the session machine's, the supervisor's notice tests from main and from 329, and 329's property test.
- Four behaviours observed through the real supervisor path, each named in the handback: a notice to a running session is steered into its current turn; a notice to an idle session begins a turn; a notice arriving while a human prompt is mid-hand-off waits and is then delivered; two "start now or refuse" prompts for one session cannot both be admitted.
- Wrong builds that must fail: one that refuses or parks a notice because a turn is running; one that lets a notice race a prompt's hand-off.
- Gates with commands, counts and exit codes: fmt, clippy `-D warnings`, tests for touched crates, the broad suite, the architecture check, the module-cycle ratchet. Hosted checks green on the pushed head.

## Stop and return to the Lead when

- The two sides cannot both be kept for some case.
- Keeping main's exact steer for a notice needs a change to the session machine beyond what 329 already makes.
- Anything would change what a sender is told, against the owner's table.

**Implementer address (added at commission):** codex-local `01a213f8-64b2-7322-a6fc-6688ff2a6b4b`, gpt-6.2-sol, high. All three seats are the same model lineage; the delivery review will say so.

## Proof, sharpened by the Verifier before the merge (accepted by the Lead, 25 November)

- **The hand-off row must go all the way.** 329's two held tests stop at a fresh durable "writing" claim; they do not re-offer through the supervisor or reach the provider. Keep them, and add: after the hand-off releases, the fresh attempt reaches **the same running turn** by exact steer, with that turn kept open until the provider has recorded the steer and the durable write has settled. Separate "a running notice works" and "a retry is eligible" cases can both pass a build that leaves this notice waiting until the turn ends; this case cannot.
- **Keep main's Cursor case:** a harness that cannot steer gives the internal "cannot steer" result and no provider queue. The owner's page names that limitation (`messages.html:89`).

## Amendment 1 (Lead, 25 November): the review's finding, accepted, and what is logged for elsewhere

The independent review of the merge head `483df40f3` said DO NOT MERGE (`evidence/2026-11-25-reading-and-checks/review-pr-329-code.md`). The Lead read the source and accepts finding 1.

- **Fix required here.** With turn A running and prompt B already placed on the queue (its caller told Queued), a notice is blocked by B at every mark while A runs, because a notice is checked against every operation that holds custody and only A's operation is exempt (`provider_operation_index.rs:441`; the property table asserts it for the `Queue`, `API Queue` and `QueueOnRun` rows). Main steered the notice into A. Rule to build: a notice waits only for an earlier operation whose outcome is unknown, or for another operation still in its reservation or hand-off (admitted and not yet placed by the owner, or dispatch-marked and not yet taken or undone). It does not wait for an operation the owner has already queued for a later turn, nor for the foreground prompt of the turn it steers.
- **Proof added:** the joined case (A open, B queued and unsent, the notice recorded by the peer as an exact steer into A, B sent once after A ends); the property table restated row by row; both hold-order tests unchanged in meaning; a wrong-build receipt with the old predicate.
- **Not in this pull request, on main already, logged for the messages project:** a running Cursor session that cannot steer ends the notice as `NoticeRefused` with no later retry after the turn; a notice whose own result is lost ends as `NotKnown` and is not offered again. The owner's 19 November page describes a retry in both. The message stays in the inbox in both.
- **Release:** the review confirms the change is user-facing, so `AGENTS.md` requires a version bump before merge. That needs the owner's word.

## Amendment 2 (Lead, 25 November): the repair is narrower than Amendment 1 said

The Implementer stopped, correctly: the live operation record cannot tell "placed on the queue by the owner" from "still in hand-off". `Admitted { queued: true }` is set at construction on the queue route, before the owner answers (`provider_operation_index.rs:96-107`), and the record machine's declared `Queued` event (`operation_record_machine.rs:81, 258`) has no production caller. Closing that gap is a change to the operation record's model and is **not** done in this pull request; it is logged.

The repair instead restores what main had for the running case. A notice whose placement is an exact steer is the owner-placed class (main's `LinePlacement`): no in-flight operation blocks it, and the owner's exact-turn check is its guard. A notice with direct placement (an idle session) keeps the pull request's notice class: it holds no admission and yields to another send's reservation or hand-off. The `foreground` field added to the notice class in the merge is removed. This replaces the rule in Amendment 1's first bullet; its proof list stands, with the property table saying what is now true for each of the two placements.

## Amendment 3 (Lead, 25 November): the notice class names its placement

The reviewer's recheck at `8c1fe1b6b` (same evidence file, section "Recheck at 8c1fe1b6b") said ACCEPT WITH FIXES: the queued-prompt finding is closed, and Amendment 2 opened a smaller one. By borrowing the owner-placed class, an exact-steer notice stopped being a notice as a **holder**. While its steer's reply is outstanding and the turn has ended, its dispatch mark makes the Host refuse a person's refuse-if-busy prompt as Busy without asking the owner. On the merge head it did not.

Rule: the notice class carries its placement, with two values (starting a turn; steering an exact turn). As an incoming request, the exact-steer placement is not blocked by in-flight holders (the unknown-outcome check stays before it); the turn-starting placement is blocked as before. As a holder, both are notices: neither blocks an independent admission and neither holds admission. The store lane's and the writer's fences are unchanged.

Proof added: the reviewer's order as a test (steer taken, reply held, turn ended, a person's refuse-if-busy prompt reaches the owner's admission path; no second provider start escapes if the held reply reports a provider-started turn); the property table for both placements, as incoming and as holder; a wrong-build receipt at `8c1fe1b6b`.

Left as they are, with no rule broken: an exact-steer notice may land in a turn just before an admitted cancel or close of that turn reaches the owner; a turn-starting notice waits behind an acknowledged queued prompt on an idle session.
