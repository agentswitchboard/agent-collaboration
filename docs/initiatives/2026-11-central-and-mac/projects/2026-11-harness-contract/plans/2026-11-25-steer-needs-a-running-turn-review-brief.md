# Review brief · the code for "a steer needs a running turn" (D48), pull request 447

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026, 23:08 EST. Duty: independent review of delivered code. You wrote none of it. Source reading only: no build, no test run, no new build folder; the builder's and the Verifier's receipts are named below for you to open.

## What to review

The change `origin/main...ab0c5c12a` on branch `feat/steer-needs-a-running-turn` in `/Users/shravansunder/code/projects/codex-router` (`git fetch origin` is done; read with `git diff origin/main...ab0c5c12a` and `git show ab0c5c12a:<path>`). Three commits: `ff36b472c`, `c32063a92`, `ab0c5c12a`.

Against:
- the plan with its ten rulings: `2026-11-25-steer-needs-a-running-turn.md` beside this file. The owner's decision D48 quoted in it is the authority;
- the builder's entries: `/Users/shravansunder/code/projects/codex-router.feat-harness-work-calls/tmp/2026-11-25-steer-needs-a-running-turn/` (entries, the wrong-build summary, the receipts);
- the Verifier's entries: `/Users/shravansunder/code/projects/codex-router.verify-link-run-registration/tmp/2026-11-25-steer-needs-a-running-turn/`.

Known and not yours to re-find: inside the builders' sandbox the Cursor Node fixture cannot watch files, so 116 tests fail there with EMFILE and four generation-ownership cases time out, on main as well; the hosted checks on this head pass all four Rust workspace shards.

## Questions, most important first

1. **Does a named steer ever start a turn, by any path?** Follow every producer of `SteerOrigin::Named` and every place a steer can turn into a prompt (`steer_replacement`, `PromptRequired`, `steer_started_new_turn`, the busy-prompt helper, the delivery-evidence path). Name any path the tests do not hold.
2. **Does auto behave exactly as on main?** Compare each auto path before and after, including the mark-undo ordering. Any difference is a finding.
3. **Do notices behave exactly as on main?** They now carry `SteerOrigin::Notice`; the Host used to derive "refuse when idle" from the notice being present.
4. **The session machine's state.** `PendingSteer` replaces `PendingPrompt` for a steer, and `wait_for_steer` no longer creates the pending record. Is there a path that reaches it with none, and what happens then? Do the transition and property tests cover the new record in both directions?
5. **What a caller sees.** The prompt tool: `NoActiveTurn` with the exact message; the ACP message route: `noActiveTurn` from both the admission error and the settled-unsent arm; a running turn whose agent cannot take input: unchanged. A named steer whose run was replaced: `StaleGeneration` through its own reason, with the old `RunReplaced` mapping untouched. Is any other public answer changed by this diff? Check the published schema snapshot and the command-line client's exit classes.
6. **The tests that changed their assertions.** Each must be one the plan names (five in the plan, two in ruling 2). Any other changed or deleted assertion is a finding.
7. **The wrong builds.** Six are recorded. Is there a wrong build that would pass all of the suite (for example: a named steer refused at admission but still replaced after hand-over; the refusal reported with an effect other than none; the same input id not reusable afterwards)?
8. **Repository rules.** No file over 1,000 lines; no source-scan test; no wall-clock wait; no stored-data or harness wire change; the version step (0.1.164), the lock file, the schema snapshot and the release note agree with the change.

## Output

One full report, everything you find, in `tmp/2026-11-25-harness-part-2/review-d48-code.md` in your worktree. First line: `READY`, `READY WITH CHANGES` or `NOT READY`. Each finding: what is wrong, file and line, the failing scenario, and its weight (must fix before merge; should fix; note). Then one message to the Lead with the first line and the path.
