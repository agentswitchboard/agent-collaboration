# People piece 1 · independent delivery review (Checker duty: review)

Commissioned by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026 21:07 EST.

- **Target:** pull request 446 of agentswitchboard/agent-collaboration, branch `feat/person-approvals-cli`, head `1b7294639f8bacbf753971c22763b2c3bba43f86`, against main `295dc6f10ab721486779283b7c706f261688f8cf`. Protected: the branch, the pull request, main. You change none of them.
- **Reviewer:** codex-local `01a21354-f3b3-7b62-b539-88d589422092`. You verified other pieces today and wrote and verified none of this one. Same model lineage (OpenAI Sol) as its Implementer and Verifier; say so in the report.
- **Governing sources:** the plan `2026-11-25-piece-1-approvals-from-the-cli.md` beside this file, whole, including the sharpened proof, the four rulings made during the build and the Lead's acceptance at its end.
- **Evidence others produced (inherited claims, not proof until you open them):** the Implementer's entries and receipts under `/Users/shravansunder/code/projects/codex-router.feat-person-approvals-cli/tmp/2026-11-25-people-piece-1/`; the Verifier's under `/Users/shravansunder/code/projects/codex-router.verify-person-approvals-cli/tmp/2026-11-25-people-piece-1/`; the pull request's hosted checks.
- **Access:** review-investigation. Read anything in the repository. **No new build folder** (the owner's rule of this evening): fetch the head and check it out detached in your own worktree `/Users/shravansunder/code/projects/codex-router.verify-link-run-registration`, and build and test only there with its normal `target/`, through the signing runner (`CC=/usr/bin/clang CXX=/usr/bin/clang++`). No exported copy, no `CARGO_TARGET_DIR`. If your host refuses the checkout, tell the Lead and review from source. Scratch for notes under that worktree's `tmp/`. No push, no edits to the branch, no staging or production, no Router process control, nothing under `$HOME/.codex*` or `$HOME/.codex-router*`, and nothing that touches the login Keychain.

## The question

Is this change correct, is it what the plan says, and can a person rely on what the commands tell them about a decision? One full report, findings ranked most severe first, each with file and line, a concrete failing scenario, and whether it is new in this change.

Look hardest where a wrong build could still pass:

1. **The four endings of a decide.** For every path through `PersonLinkClient::call` and the connection machine: is "not sent" returned only when nothing could have been written; is "unknown" returned for every ending after a possible write that is neither a decide reply nor a typed refusal; can a typed refusal or a decide reply ever be reported as unknown, or an unknown as a plain failure? Consider: the deadline firing during the write; a reconnect close crossing the write; the second upgrade failing after a first attempt was written; a reply for an older correlation; cancellation of the future.
2. **The replay.** After a lifetime close the machine sends the pending call again. For a decide: the same request id, operation id and answer, never a new id. Is there any path where the client makes a second decide with different content, or replays a call that was already answered?
3. **The operation id.** Minted once, written to stderr and flushed before any network act, in both output modes; the retry command printed for "unknown" reproduces the same decision exactly (the target path's quoting, the answer, `--json`).
4. **The machine.** One closed set of calls; states and edges unchanged; a reply of another call's type or for another organization. Does the model test cover the new calls in both directions of the transition table?
5. **The layer policy and the re-exports.** The CLI names approval types only through `central_person_link_client::approvals`; that module re-exports only what the client's methods take and return or the commands print; the policy file is unchanged. Is the re-export a clean seam or a way around the policy?
6. **Test support in a library crate.** `central-person-link-client/src/test_support/` behind the `test-support` feature, with optional dependencies: can it reach a shipping build of the CLI (feature unification through dev-dependencies, the workspace's default features)? Check the feature graph of the released binary.
7. **Output a person reads.** Each outcome's line and exit class; text from central printed safely (control characters, long text); `read` prints every option id a decide needs.
8. **The protocol crate.** Three accessors on `RequestView`: borrowed, no change to fields, Serde, schema or the generated contract.
9. Anything the plan does not name that the change adds, and any existing test whose assertion changed (the workspace list journey must be unchanged in meaning).

Also: the release rule (user-facing; the Lead advances the version at merge), and the public-repository rule over the whole diff, the fixtures and the commit messages.

## Output

`tmp/2026-11-25-people-piece-1/review-people-piece-1-code.md` in your worktree. First line: `ACCEPT`, `ACCEPT WITH FIXES` (list them) or `DO NOT MERGE`. Then the findings, what you ran with commands and counts, and what you did not cover. One line back to the Lead with the path and the first line.
